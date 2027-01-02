// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! A model of the chip for tests on a PC. Never built for the board.
//!
//! It is written from the same public facts as the driver (sources in
//! [`super::regs`]), by the same people. So it shows that the driver agrees
//! with our reading of those facts, not that the facts are right or complete.
//! What is made up is marked "assumed"; the first board run corrects it.
//!
//! It keeps its own copy of every number, and panics on a write that must
//! never happen, on a write it does not know, and on a memory access outside
//! the block the driver was given. Those panics are the test failing.

use alloc::alloc::{alloc, dealloc, handle_alloc_error};
use alloc::collections::{BTreeMap, VecDeque};
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::alloc::Layout;
use core::cell::RefCell;
use core::ptr::NonNull;

use super::attach::{Attached, Host};
use super::memory::{DmaBlock, Shared, BLOCK_ALIGN, BLOCK_SIZE, BUFFER_SIZE, LINE_BYTES};
use super::regs::{Reg, Registers, Width, Write};
use super::Rtl8168;
use crate::LinkSpeed;

/// The model's address: from the range RFC 7042 sets aside for documents.
pub const MODEL_MAC: [u8; 6] = [0x00, 0x00, 0x5e, 0x00, 0x53, 0x01];
/// Where the chip sees the block: above 4 GiB, and not where the CPU sees it.
pub const MODEL_BUS: u64 = 0x12_3456_7000;

const OWN: u32 = 1 << 31;
const END: u32 = 1 << 30;
const FIRST: u32 = 1 << 29;
const LAST: u32 = 1 << 28;

/// Writes kept in the log; later ones are not recorded.
const LOG_LIMIT: usize = 8192;

/// What the chip leaves in the rest of an entry it is done with. Assumed: a
/// real chip writes at least part of it, and nothing in it may be relied on.
pub const SPOILED_OPTIONS: u32 = 0xbad0_bad0;
/// Outside the block, so the model panics when it is sent there.
pub const SPOILED_ADDRESS: u64 = 0xbad0_bad0_bad0_bad0;

/// Things that go wrong on request.
#[derive(Debug, Clone, Copy)]
pub struct Faults {
    /// The reset bit stays set.
    pub reset_never_completes: bool,
    /// How long a reset takes, in microseconds.
    pub reset_takes: u64,
    /// How long one PHY access takes, in microseconds.
    pub phy_takes: u64,
    /// The PHY window never says "done".
    pub phy_never_ready: bool,
    /// The same for the extended registers and for the PCIe side's PHY.
    pub extended_never_ready: bool,
    pub pcie_phy_never_ready: bool,
    /// The queues never empty and the buffer list is never ready.
    pub controller_never_ready: bool,
    /// The PHY never finishes a restart.
    pub phy_restarts_forever: bool,
    /// Transmit entries stay with the chip.
    pub holds_transmit: bool,
    /// Every read returns all ones and writes go nowhere.
    pub gone: bool,
    /// The cable comes and goes, changing after this many microseconds.
    pub flaps_every: Option<u64>,
    /// The PHY status byte reads as this.
    pub phy_status: Option<u8>,
}

impl Default for Faults {
    fn default() -> Self {
        Self {
            reset_never_completes: false,
            reset_takes: 50,
            phy_takes: 20,
            phy_never_ready: false,
            extended_never_ready: false,
            pcie_phy_never_ready: false,
            controller_never_ready: false,
            phy_restarts_forever: false,
            holds_transmit: false,
            gone: false,
            flaps_every: None,
            phy_status: None,
        }
    }
}

/// A ring entry as it lies in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub flags: u32,
    pub options: u32,
    pub address: u64,
}

/// What became of a frame that arrived on the cable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    Stored,
    /// The receive filter did not let it in.
    Filtered,
    /// No descriptor was free.
    Lost,
    /// Receiver off, no link, or bus mastering off.
    Deaf,
}

/// The model's own counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ModelCounters {
    pub stored: u64,
    pub filtered: u64,
    pub lost: u64,
    pub sent: u64,
    pub resets: u64,
    /// Register reads and writes.
    pub accesses: u64,
}

/// Something the driver did, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Write {
        offset: u16,
        width: Width,
        value: u32,
    },
    /// A barrier, and what two entries held at that moment: the next one the
    /// chip will send, and the oldest one it has received into and not been
    /// given back. If it has been given back all, the one given back last.
    /// Both as the CPU sees them: that much may have reached memory by then.
    Barrier { transmit: Entry, receive: Entry },
}

/// How the CPU's cache and the chip's view of memory go together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cache {
    /// The chip sees what the CPU writes, and the other way round.
    Coherent,
    /// Neither sees the other before the driver asks for it: a cache that
    /// keeps everything as long as it can.
    Kept,
    /// The same, but at every barrier each changed line goes to memory by
    /// itself: a cache that is always short of room.
    Evicting,
}

struct Memory {
    /// What the CPU sees: memory itself, or its cache.
    start: NonNull<u8>,
    /// Without coherence, what the chip sees, and what the cache held when a
    /// line last came from there or went there. Otherwise not used.
    chips: NonNull<u8>,
    unchanged: NonNull<u8>,
    cache: Cache,
    taken: bool,
}

impl Memory {
    const LAYOUT: Layout = match Layout::from_size_align(BLOCK_SIZE, BLOCK_ALIGN) {
        Ok(layout) => layout,
        Err(_) => panic!("the block's layout is valid"),
    };

    /// Full of ones, as somebody else may have left it: entries that the chip
    /// owns, with addresses outside the block.
    fn new() -> Self {
        let block = || {
            // SAFETY: the size is not zero.
            let start = unsafe { alloc(Self::LAYOUT) };
            let Some(start) = NonNull::new(start) else {
                handle_alloc_error(Self::LAYOUT)
            };
            // SAFETY: just allocated with this size.
            unsafe { start.as_ptr().write_bytes(0xff, BLOCK_SIZE) };
            start
        };
        Self {
            start: block(),
            chips: block(),
            unchanged: block(),
            cache: Cache::Kept,
            taken: false,
        }
    }

    fn offset(bus: u64, length: usize) -> usize {
        let offset = bus.wrapping_sub(MODEL_BUS);
        assert!(
            offset <= BLOCK_SIZE as u64 && length as u64 <= BLOCK_SIZE as u64 - offset,
            "the chip was sent outside its memory"
        );
        offset as usize
    }

    /// The chip's access to `length` bytes at a bus address.
    fn at(&self, bus: u64, length: usize) -> *mut u8 {
        let start = match self.cache {
            Cache::Coherent => self.start,
            Cache::Kept | Cache::Evicting => self.chips,
        };
        // SAFETY: `offset` checks against the allocation's size.
        unsafe { start.as_ptr().add(Self::offset(bus, length)) }
    }

    /// What the driver asks for with [`Registers::to_memory`], and what a
    /// cache may do by itself: changed lines go to memory, then every line
    /// comes from there.
    fn write_back(&mut self, offset: usize, length: usize) {
        if self.cache == Cache::Coherent {
            return;
        }
        assert!(offset.is_multiple_of(LINE_BYTES) && length.is_multiple_of(LINE_BYTES));
        assert!(offset + length <= BLOCK_SIZE);
        for line in (offset..offset + length).step_by(LINE_BYTES) {
            // SAFETY: the line is inside all three allocations, which are
            // separate, and no reference into them exists.
            unsafe {
                let cached = self.start.as_ptr().add(line);
                let chips = self.chips.as_ptr().add(line);
                let unchanged = self.unchanged.as_ptr().add(line);
                let now = cached.cast::<[u8; LINE_BYTES]>().read_volatile();
                if now != unchanged.cast::<[u8; LINE_BYTES]>().read() {
                    chips.copy_from_nonoverlapping(cached, LINE_BYTES);
                }
                cached.copy_from_nonoverlapping(chips, LINE_BYTES);
                unchanged.copy_from_nonoverlapping(chips, LINE_BYTES);
            }
        }
    }

    fn read_word(&self, bus: u64) -> u32 {
        assert!(bus.is_multiple_of(4));
        // SAFETY: inside the allocation (`at`) and aligned.
        u32::from_le(unsafe { self.at(bus, 4).cast::<u32>().read_volatile() })
    }

    /// The same as the CPU would see it.
    fn read_word_as_cpu(&self, bus: u64) -> u32 {
        assert!(bus.is_multiple_of(4));
        let offset = Self::offset(bus, 4);
        // SAFETY: as in `read_word`.
        u32::from_le(unsafe {
            self.start
                .as_ptr()
                .add(offset)
                .cast::<u32>()
                .read_volatile()
        })
    }

    fn write_word(&mut self, bus: u64, value: u32) {
        assert!(bus.is_multiple_of(4));
        // SAFETY: as in `read_word`.
        unsafe { self.at(bus, 4).cast::<u32>().write_volatile(value.to_le()) }
    }

    fn read_bytes(&self, bus: u64, length: usize) -> Vec<u8> {
        let from = self.at(bus, length);
        (0..length)
            // SAFETY: all `length` bytes are inside the allocation.
            .map(|i| unsafe { from.add(i).read_volatile() })
            .collect()
    }

    fn write_bytes(&mut self, bus: u64, bytes: &[u8]) {
        let to = self.at(bus, bytes.len());
        for (i, byte) in bytes.iter().enumerate() {
            // SAFETY: all of `bytes` fits inside the allocation.
            unsafe { to.add(i).write_volatile(*byte) }
        }
    }

    /// Spoil a buffer for everybody who still looks at it.
    fn spoil(&mut self, bus: u64) {
        let offset = Self::offset(bus, 64);
        for view in [self.start, self.chips, self.unchanged] {
            // SAFETY: inside the allocation.
            unsafe { view.as_ptr().add(offset).write_bytes(0xa5, 64) };
        }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        for block in [self.start, self.chips, self.unchanged] {
            // SAFETY: allocated in `new` with this layout. The only other
            // pointer is in the block inside an `Rtl8168<Model>`. That driver
            // also owns a handle to this model and gives neither away, so it
            // is gone too.
            unsafe { dealloc(block.as_ptr(), Self::LAYOUT) }
        }
    }
}

/// Registers that the start-up settings change and a reset puts back.
/// The values are assumed, and chosen so that every change shows.
#[derive(Debug, Clone)]
struct ChipSettings {
    saving: u8,
    controller: u8,
    gate: u32,
    ocp: BTreeMap<u16, u16>,
    extended: BTreeMap<u16, u32>,
}

impl ChipSettings {
    fn after_reset() -> Self {
        Self {
            saving: 0xc3,
            // Empty queues, buffer list ready, not in our hands.
            controller: 0xb2,
            gate: 0x0008_0000,
            ocp: BTreeMap::from([
                (0xc094, 0x1111),
                (0xc09e, 0x2222),
                (0xd412, 0xf123),
                (0xd420, 0xf000),
                (0xe052, 0x6001),
                (0xe056, 0x0f8f),
                (0xe0d6, 0x0200),
                (0xe63e, 0x3333),
                (0xe8de, 0x4001),
            ]),
            extended: BTreeMap::from([
                (0x0b8, 0x1111_2222),
                (0x0c0, 0x3333_4444),
                (0x0c8, 0x5555_6666),
                (0x0cc, 0x7777_8888),
                (0x0d0, 0x9999_aaaa),
                (0x0dc, 0xbbbb_cc03),
                (0x0e8, 0xdddd_eeee),
                (0x1b0, 0x0001_1000),
                (0x5f0, 0xffff_0000),
            ]),
        }
    }
}

struct Chip {
    memory: Memory,
    faults: Faults,
    counters: ModelCounters,
    log: Vec<Event>,
    now: u64,
    access_time: u64,
    bus_master: bool,

    version_bits: u32,
    variant: u8,
    mac: [u8; 6],
    resetting_until: Option<u64>,
    enabled: u8,
    unlocked: bool,
    interrupt_mask: u16,
    events: u16,
    tx_config: u32,
    rx_config: u32,
    groups: [u32; 2],
    c_plus: u16,
    rx_max: u16,
    tx_max: u8,
    tx_ring: u64,
    rx_ring: u64,
    tx_next: u64,
    rx_next: u64,
    /// Transmit entries the chip has written over on request, and the flags
    /// it put there.
    tx_rewritten: BTreeMap<u64, u32>,
    /// Entries received into and not yet seen back.
    rx_filled: u64,
    mac_ocp: u32,
    settings: ChipSettings,
    /// Registers of the PHY on the PCIe side. A reset leaves them alone.
    pcie_phy: BTreeMap<u16, u16>,
    extended_value: u32,
    /// Request in the window, and when it is done.
    extended_window: (u32, u64),
    pcie_phy_window: (u32, u64),

    phy: BTreeMap<u16, u16>,
    phy_restarts_until: Option<u64>,
    phy_word_index: u16,
    /// Words behind the PHY's index register.
    phy_words: BTreeMap<u16, u16>,
    phy_window: u32,
    phy_ready_at: Option<u64>,
    cable: Option<(LinkSpeed, bool)>,
    negotiation_time: u64,
    negotiated_at: Option<u64>,
    link_was_up: bool,

    sent: VecDeque<Vec<u8>>,
}

/// The chip, its memory, and the cable. Clones are handles to the same chip,
/// so a test keeps one and gives the other to the driver.
#[derive(Clone)]
pub struct Model(Rc<RefCell<Chip>>);

impl Default for Model {
    fn default() -> Self {
        Self::new()
    }
}

impl Model {
    /// A chip as after power-on, with a gigabit cable plugged in.
    pub fn new() -> Self {
        let phy = BTreeMap::from([
            (0xa400, 0x1000),
            (0xa404, 0x001c),
            (0xa406, 0xc800),
            (0xa408, 0),
            (0xa412, 0),
            // Assumed, from here on.
            (0xa42c, 0x4000),
            (0xa430, 0x1107),
            (0xa442, 0x0281),
            (0xa5d0, 0x0006),
            (0xbcdc, 0x0009),
            (0xbcde, 0x1234),
            (0xc426, 8000),
        ]);
        Self(Rc::new(RefCell::new(Chip {
            memory: Memory::new(),
            faults: Faults::default(),
            counters: ModelCounters::default(),
            log: Vec::new(),
            now: 1_000_000,
            access_time: 1,
            bus_master: false,
            version_bits: 0x541 << 20,
            variant: 0,
            mac: MODEL_MAC,
            resetting_until: None,
            enabled: 0,
            unlocked: false,
            interrupt_mask: 0,
            events: 0,
            tx_config: 0,
            rx_config: 0,
            groups: [0; 2],
            c_plus: 0x2060,
            rx_max: 0,
            tx_max: 0,
            tx_ring: 0,
            rx_ring: 0,
            tx_next: 0,
            rx_next: 0,
            tx_rewritten: BTreeMap::new(),
            rx_filled: 0,
            mac_ocp: 0,
            settings: ChipSettings::after_reset(),
            pcie_phy: BTreeMap::from([
                (0x01, 0),
                (0x04, 0),
                (0x05, 0),
                (0x06, 0),
                (0x1d, 0x4000),
                (0x1e, 0x2800),
            ]),
            extended_value: 0,
            extended_window: (0, 0),
            pcie_phy_window: (0, 0),
            phy,
            phy_restarts_until: None,
            phy_word_index: 0,
            phy_words: BTreeMap::from([(0x801e, 0), (0x808a, 0x1035), (0x0811, 0x0001)]),
            phy_window: 0,
            phy_ready_at: None,
            cable: Some((LinkSpeed::Mbps1000, true)),
            negotiation_time: 2_000,
            negotiated_at: None,
            link_was_up: false,
            sent: VecDeque::new(),
        })))
    }

    /// A chip that the firmware has used and left running: interrupts on,
    /// traffic on, rings in memory that is not the driver's.
    pub fn left_running_by_firmware() -> Self {
        let model = Self::new();
        {
            let mut chip = model.0.borrow_mut();
            chip.enabled = 0x0c;
            chip.interrupt_mask = 0x003f;
            chip.events = 0x0025;
            chip.tx_ring = 0x8000_0000;
            chip.rx_ring = 0x8000_1000;
            chip.rx_config = 0x0000_ef0f;
            chip.negotiated_at = Some(0);
            chip.bus_master = true;
        }
        model
    }

    /// Whether the chip may use memory by itself.
    pub fn is_bus_master(&self) -> bool {
        self.0.borrow().bus_master
    }

    /// A driver for this chip. One driver per model.
    pub fn driver(&self) -> Rtl8168<Self> {
        Rtl8168::new(self.clone(), self.dma_block())
    }

    /// A driver that keeps the transmitter off. One driver per model.
    pub fn receive_only_driver(&self) -> Rtl8168<Self> {
        Rtl8168::receive_only(self.clone(), self.dma_block())
    }

    /// A driver that looks after these surroundings. One driver per model.
    pub fn attached<H: Host>(&self, host: H, receive_only: bool) -> Attached<Self, H> {
        Attached::new(self.clone(), self.dma_block(), host, receive_only)
    }

    /// The memory for the driver. Not public: the block points into memory
    /// that goes with the last handle, so safe code must not get it alone.
    ///
    /// ```compile_fail,E0624
    /// let block = smallaios_net::rtl8168::model::Model::new().dma_block();
    /// ```
    fn dma_block(&self) -> DmaBlock {
        let mut chip = self.0.borrow_mut();
        assert!(!chip.memory.taken, "the block was handed out already");
        chip.memory.taken = true;
        // SAFETY: the allocation has this size and alignment. It lives as
        // long as any handle, and the one caller puts the block into a driver
        // together with a handle. Only the modelled chip and that driver
        // touch it.
        match unsafe { DmaBlock::new(chip.memory.start, MODEL_BUS, BLOCK_SIZE) } {
            Ok(block) => block,
            Err(error) => panic!("the model's own block is refused: {error:?}"),
        }
    }

    /// How the cache behaves. Before a driver is made; a new model has
    /// [`Cache::Kept`].
    pub fn set_cache(&self, cache: Cache) {
        let mut chip = self.0.borrow_mut();
        assert!(!chip.memory.taken, "the cache changed under the driver");
        chip.memory.cache = cache;
    }

    pub fn set_faults(&self, change: impl FnOnce(&mut Faults)) {
        change(&mut self.0.borrow_mut().faults);
    }

    /// The version number (bits 20 to 31 of the transmit configuration).
    pub fn set_version(&self, xid: u16) {
        self.0.borrow_mut().version_bits = u32::from(xid) << 20;
    }

    pub fn set_variant(&self, variant: u8) {
        self.0.borrow_mut().variant = variant;
    }

    pub fn set_mac(&self, mac: [u8; 6]) {
        self.0.borrow_mut().mac = mac;
    }

    /// The word the PHY gives as its patch version.
    pub fn set_patch_word(&self, word: u16) {
        self.0.borrow_mut().phy_words.insert(0x801e, word);
    }

    /// The count from which the chip's timing is worked out.
    pub fn set_phy_count(&self, count: u16) {
        self.0.borrow_mut().phy.insert(0xc426, count);
    }

    pub fn set_phy_id(&self, id: u32) {
        let mut chip = self.0.borrow_mut();
        chip.phy.insert(0xa404, (id >> 16) as u16);
        chip.phy.insert(0xa406, id as u16);
    }

    /// Plug in a cable with this speed and duplex, or pull it.
    pub fn set_cable(&self, cable: Option<(LinkSpeed, bool)>) {
        let mut chip = self.0.borrow_mut();
        chip.cable = cable;
        if chip.negotiated_at.is_some() {
            chip.negotiated_at = Some(chip.now + chip.negotiation_time);
        }
    }

    pub fn set_negotiation_time(&self, microseconds: u64) {
        self.0.borrow_mut().negotiation_time = microseconds;
    }

    /// Bus mastering, as the board switches it in configuration space. Must
    /// not come before the chip was reset and given the driver's rings.
    pub fn set_bus_master(&self, on: bool) {
        let mut chip = self.0.borrow_mut();
        if on {
            assert!(chip.counters.resets > 0, "bus mastering before the reset");
            chip.memory.at(chip.tx_ring, 4096);
            chip.memory.at(chip.rx_ring, 4096);
        }
        chip.bus_master = on;
    }

    /// Let time pass.
    pub fn advance(&self, microseconds: u64) {
        self.0.borrow_mut().now += microseconds;
    }

    /// The model's time in microseconds. Each register access takes one.
    pub fn time(&self) -> u64 {
        self.0.borrow().now
    }

    pub fn counters(&self) -> ModelCounters {
        self.0.borrow().counters
    }

    /// Everything the driver did since the last call.
    pub fn take_log(&self) -> Vec<Event> {
        core::mem::take(&mut self.0.borrow_mut().log)
    }

    /// The next frame the chip put on the cable.
    pub fn next_sent(&self) -> Option<Vec<u8>> {
        self.0.borrow_mut().sent.pop_front()
    }

    /// A frame (without check bytes) arrives on the cable.
    pub fn deliver(&self, frame: &[u8]) -> Delivery {
        let mut chip = self.0.borrow_mut();
        if !chip.can_receive() {
            return Delivery::Deaf;
        }
        if !chip.passes_filter(frame) {
            chip.counters.filtered += 1;
            return Delivery::Filtered;
        }
        let mut bytes = frame.to_vec();
        bytes.resize(frame.len() + 4, 0xfc); // stands in for the check bytes
        let flags = FIRST | LAST | bytes.len() as u32 & 0x3fff;
        chip.store(&bytes, flags)
    }

    /// Fill the next receive entry with these bytes and these flags, whatever
    /// they say. Bytes that do not fit the buffer are cut off: the chip
    /// stays inside its memory, its words may still lie.
    pub fn deliver_raw(&self, bytes: &[u8], flags: u32) -> Delivery {
        let mut chip = self.0.borrow_mut();
        if !chip.can_receive() {
            return Delivery::Deaf;
        }
        chip.store(bytes, flags)
    }

    /// Write over an entry of the transmit ring, at any time and with any
    /// flags, ownership and end mark included. The rest of the entry is
    /// spoiled. The chip does not send from an entry it has written itself. If
    /// it gives back the one it is at, it goes on to the next.
    pub fn rewrite_transmit_entry(&self, index: u64, flags: u32) {
        let mut chip = self.0.borrow_mut();
        let ring = chip.tx_ring;
        chip.finish(ring, index, flags);
        chip.tx_rewritten.insert(index, flags);
        if index == chip.tx_next && flags & OWN == 0 {
            chip.tx_next = (index + 1) % 256;
        }
    }

    /// Set bits in the interrupt status, as if the chip had.
    pub fn raise_events(&self, events: u16) {
        self.0.borrow_mut().events |= events;
    }

    /// An entry in the receive ring.
    pub fn receive_entry(&self, index: u64) -> Entry {
        let chip = self.0.borrow();
        chip.entry(chip.rx_ring, index)
    }

    /// An entry in the transmit ring.
    pub fn transmit_entry(&self, index: u64) -> Entry {
        let chip = self.0.borrow();
        chip.entry(chip.tx_ring, index)
    }

    /// The whole block as the chip sees it.
    pub fn memory(&self) -> Vec<u8> {
        self.0.borrow().memory.read_bytes(MODEL_BUS, BLOCK_SIZE)
    }

    /// What the receive buffer of an entry holds now.
    pub fn receive_buffer(&self, index: u64) -> Vec<u8> {
        let first = MODEL_BUS + 2 * 4096 + 256 * 2048;
        let chip = self.0.borrow();
        chip.memory.read_bytes(first + index * 2048, 2048)
    }

    /// Value of a PHY register.
    pub fn phy_register(&self, address: u16) -> Option<u16> {
        self.0.borrow().phy.get(&address).copied()
    }

    /// Value of a word behind the PHY's index register.
    pub fn phy_word(&self, index: u16) -> Option<u16> {
        self.0.borrow().phy_words.get(&index).copied()
    }

    /// Every register that the start-up settings change, except the PHY's:
    /// where it is, its number, its value.
    pub fn settings(&self) -> Vec<(&'static str, u16, u32)> {
        let chip = self.0.borrow();
        let kept = &chip.settings;
        let mut all = Vec::from([
            ("direct", 0xd0, kept.saving.into()),
            ("direct", 0xd3, kept.controller.into()),
            ("direct", 0xf0, kept.gate),
        ]);
        all.extend(kept.ocp.iter().map(|(&at, &v)| ("ocp", at, v.into())));
        all.extend(kept.extended.iter().map(|(&at, &v)| ("extended", at, v)));
        all.extend(
            chip.pcie_phy
                .iter()
                .map(|(&at, &v)| ("pcie phy", at, v.into())),
        );
        all
    }

    /// Whether interrupts are masked and both rings are the driver's.
    pub fn belongs_to_driver(&self) -> bool {
        let chip = self.0.borrow();
        chip.interrupt_mask == 0 && chip.tx_ring == MODEL_BUS && chip.rx_ring == MODEL_BUS + 4096
    }

    /// Whether the receiver or the transmitter is on.
    pub fn has_traffic_on(&self) -> bool {
        self.0.borrow().enabled & 0x0c != 0
    }

    /// Read a register by number.
    pub fn raw_read(&self, offset: u16, width: Width) -> u32 {
        self.0.borrow_mut().read(offset, width)
    }

    /// Write a register by number, checks included.
    pub fn raw_write(&self, offset: u16, width: Width, value: u32) {
        self.0.borrow_mut().write(offset, width, value);
    }
}

impl Registers for Model {
    fn read(&mut self, reg: Reg) -> u32 {
        self.raw_read(reg.offset(), reg.width())
    }

    fn write(&mut self, op: Write) {
        let access = op.encode();
        self.raw_write(access.offset(), access.width(), access.value());
    }

    fn barrier(&mut self) {
        self.0.borrow_mut().barrier();
    }

    fn to_memory(&mut self, part: Shared) {
        let mut chip = self.0.borrow_mut();
        let offset = part.start().addr().get() - chip.memory.start.addr().get();
        // What the cache holds of a receive buffer is thrown away only after
        // the CPU has seen that the chip is done with it. Thrown away before,
        // it could come back old.
        if let Some(into) = offset.checked_sub(Chip::RECEIVE_BUFFERS) {
            let entry = chip.entry_as_cpu(Chip::RECEIVE_RING, (into / BUFFER_SIZE) as u64);
            assert_eq!(entry.flags & OWN, 0, "a buffer read before its entry");
        }
        chip.memory.write_back(offset, part.length());
    }

    fn now(&mut self) -> u64 {
        self.time()
    }
}

impl Chip {
    fn record(&mut self, event: Event) {
        if self.log.len() < LOG_LIMIT {
            self.log.push(event);
        }
    }

    fn entry(&self, ring: u64, index: u64) -> Entry {
        let at = ring + index * 16;
        let low = u64::from(self.memory.read_word(at + 8));
        let high = u64::from(self.memory.read_word(at + 12));
        Entry {
            flags: self.memory.read_word(at),
            options: self.memory.read_word(at + 4),
            address: high << 32 | low,
        }
    }

    fn entry_as_cpu(&self, ring: u64, index: u64) -> Entry {
        let word = |i: u64| self.memory.read_word_as_cpu(ring + index * 16 + 4 * i);
        Entry {
            flags: word(0),
            options: word(1),
            address: u64::from(word(3)) << 32 | u64::from(word(2)),
        }
    }

    /// The chip is done with an entry: new flags, and the rest spoiled.
    fn finish(&mut self, ring: u64, index: u64, flags: u32) {
        let at = ring + index * 16;
        self.memory.write_word(at + 4, SPOILED_OPTIONS);
        self.memory.write_word(at + 8, SPOILED_ADDRESS as u32);
        self.memory
            .write_word(at + 12, (SPOILED_ADDRESS >> 32) as u32);
        self.memory.write_word(at, flags);
    }

    /// Where the driver's layout puts it; the chip may not know yet.
    const RECEIVE_RING: u64 = MODEL_BUS + 4096;
    const RECEIVE_BUFFERS: usize = BLOCK_SIZE - 256 * BUFFER_SIZE;

    /// Entry number `back` before the next one to fill.
    const fn filled(&self, back: u64) -> u64 {
        (self.rx_next + 256 - back) % 256
    }

    /// Forget filled entries that the chip owns again.
    fn notice_what_came_back(&mut self) {
        while self.rx_filled > 0 {
            let oldest = self.entry(Self::RECEIVE_RING, self.filled(self.rx_filled));
            if oldest.flags & OWN == 0 {
                return;
            }
            self.rx_filled -= 1;
        }
    }

    fn barrier(&mut self) {
        if self.memory.cache == Cache::Evicting {
            self.memory.write_back(0, BLOCK_SIZE);
        }
        self.notice_what_came_back();
        let transmit = self.entry_as_cpu(MODEL_BUS, self.tx_next);
        let oldest = self.filled(self.rx_filled.max(1));
        let receive = self.entry_as_cpu(Self::RECEIVE_RING, oldest);
        self.record(Event::Barrier { transmit, receive });
        // Entries that the driver has made ready to go back. This barrier is
        // the last thing that holds its reads of the frame before the
        // hand-back, so from here on the buffer may change under it.
        for back in 1..=self.rx_filled {
            let entry = self.entry_as_cpu(Self::RECEIVE_RING, self.filled(back));
            if entry.flags & OWN == 0 && entry.address != SPOILED_ADDRESS {
                self.memory.spoil(entry.address);
            }
        }
    }

    fn link(&self) -> Option<(LinkSpeed, bool)> {
        let out = self
            .faults
            .flaps_every
            .is_some_and(|every| self.now / every.max(1) % 2 == 1);
        let negotiated = self.negotiated_at.is_some_and(|at| at <= self.now);
        self.cable.filter(|_| negotiated && !out)
    }

    /// Let what is due by now happen.
    fn catch_up(&mut self) {
        if let Some(until) = self.resetting_until {
            if until <= self.now && !self.faults.reset_never_completes {
                self.resetting_until = None;
                self.counters.resets += 1;
            }
        }
        let up = self.link().is_some();
        if up != self.link_was_up {
            self.link_was_up = up;
            self.events |= 1 << 5;
        }
    }

    fn read(&mut self, offset: u16, width: Width) -> u32 {
        self.counters.accesses += 1;
        self.now += self.access_time;
        if self.faults.gone {
            return width.all_ones();
        }
        self.catch_up();
        match (offset, width) {
            (0x00..=0x05, Width::Bits8) => self.mac[usize::from(offset)].into(),
            (0x37, Width::Bits8) => {
                let resetting = self.resetting_until.is_some();
                u32::from(self.enabled) | u32::from(resetting) << 4
            }
            (0x3e, Width::Bits16) => self.events.into(),
            (0x40, Width::Bits32) => {
                let empty = !self.faults.controller_never_ready;
                self.version_bits | self.tx_config | u32::from(empty) << 11
            }
            (0x6c, Width::Bits8) => self.phy_status().into(),
            (0x70, Width::Bits32) => {
                assert_eq!(
                    self.extended_window.1, 0,
                    "an answer taken before it was there"
                );
                self.extended_value
            }
            (0x74, Width::Bits32) => {
                let (request, done_at) = self.extended_window;
                if done_at != 0 && done_at <= self.now && !self.faults.extended_never_ready {
                    self.extended_window = (self.extended_request(request), 0);
                }
                self.extended_window.0
            }
            (0x80, Width::Bits32) => {
                let (request, done_at) = self.pcie_phy_window;
                if done_at != 0 && done_at <= self.now && !self.faults.pcie_phy_never_ready {
                    self.pcie_phy_window = (self.pcie_phy_request(request), 0);
                }
                self.pcie_phy_window.0
            }
            (0xb0, Width::Bits32) => self.mac_ocp,
            (0xd0, Width::Bits8) => self.settings.saving.into(),
            (0xd3, Width::Bits8) if self.faults.controller_never_ready => {
                u32::from(self.settings.controller) & !0x32
            }
            (0xd3, Width::Bits8) => self.settings.controller.into(),
            (0xf0, Width::Bits32) => self.settings.gate,
            (0xb8, Width::Bits32) => self.phy_answer(),
            (0xe0, Width::Bits16) => self.c_plus.into(),
            _ => panic!("the model has no register to read at {offset:#x}, {width:?}"),
        }
    }

    /// A request to the extended registers is done: the window's new value.
    fn extended_request(&mut self, request: u32) -> u32 {
        let address = (request & 0xfff) as u16;
        let register = self
            .settings
            .extended
            .get_mut(&address)
            .unwrap_or_else(|| panic!("the model has no extended register {address:#x}"));
        if request & 1 << 31 == 0 {
            self.extended_value = *register;
            return request | 1 << 31;
        }
        for byte in 0..4 {
            if request >> 12 & 1 << byte != 0 {
                let mask = 0xff << (8 * byte);
                *register = *register & !mask | self.extended_value & mask;
            }
        }
        request & !(1 << 31)
    }

    /// The same for the PHY on the PCIe side.
    fn pcie_phy_request(&mut self, request: u32) -> u32 {
        let address = (request >> 16 & 0x1f) as u16;
        let register = self
            .pcie_phy
            .get_mut(&address)
            .unwrap_or_else(|| panic!("the model has no PCIe PHY register {address:#x}"));
        if request & 1 << 31 == 0 {
            return 1 << 31 | request & 0x1f_0000 | u32::from(*register);
        }
        *register = request as u16;
        request & !(1 << 31)
    }

    fn phy_status(&self) -> u8 {
        if let Some(status) = self.faults.phy_status {
            return status;
        }
        match self.link() {
            None => 0,
            Some((speed, full)) => {
                let speed = match speed {
                    LinkSpeed::Mbps10 => 0x04,
                    LinkSpeed::Mbps100 => 0x08,
                    LinkSpeed::Mbps1000 => 0x10,
                };
                0x02 | speed | u8::from(full)
            }
        }
    }

    fn phy_restarts(&self) -> bool {
        self.faults.phy_restarts_forever && self.phy_restarts_until.is_some()
            || self
                .phy_restarts_until
                .is_some_and(|until| until > self.now)
    }

    fn phy_answer(&mut self) -> u32 {
        if !self.faults.phy_never_ready && self.phy_ready_at.is_some_and(|at| at <= self.now) {
            self.phy_ready_at = None;
            let address = ocp_address(self.phy_window);
            if self.phy_window & 1 << 31 != 0 {
                self.phy_window &= !(1 << 31);
            } else {
                let value = match address {
                    0xa438 => *self
                        .phy_words
                        .get(&self.phy_word_index)
                        .expect("a PHY word was read before it was chosen"),
                    0xa400 if self.phy_restarts() => 0x8000,
                    _ => *self
                        .phy
                        .get(&address)
                        .unwrap_or_else(|| panic!("the model has no PHY register {address:#x}")),
                };
                self.phy_window = 1 << 31 | self.phy_window & 0x7fff_0000 | u32::from(value);
            }
        }
        self.phy_window
    }

    fn write(&mut self, offset: u16, width: Width, value: u32) {
        self.counters.accesses += 1;
        self.now += self.access_time;
        Self::refuse_what_must_never_be_written(offset, width, value);
        self.record(Event::Write {
            offset,
            width,
            value,
        });
        if self.faults.gone {
            return;
        }
        self.catch_up();
        // Assumed: nothing but the command register matters during a reset.
        assert!(
            self.resetting_until.is_none() || offset == 0x37,
            "register {offset:#x} was written during a reset"
        );
        match (offset, width) {
            (0x08, Width::Bits32) => self.groups[0] = value,
            (0x0c, Width::Bits32) => self.groups[1] = value,
            (0x20, Width::Bits32) if self.unlocked => set_low(&mut self.tx_ring, value),
            (0x24, Width::Bits32) if self.unlocked => set_high(&mut self.tx_ring, value),
            (0xe4, Width::Bits32) if self.unlocked => set_low(&mut self.rx_ring, value),
            (0xe8, Width::Bits32) if self.unlocked => set_high(&mut self.rx_ring, value),
            (0xda, Width::Bits16) if self.unlocked => self.rx_max = value as u16,
            (0xec, Width::Bits8) if self.unlocked => self.tx_max = value as u8,
            (0xe0, Width::Bits16) if self.unlocked => self.c_plus = value as u16,
            (0x20 | 0x24 | 0xda | 0xe0 | 0xe4 | 0xe8 | 0xec, _) => {
                panic!("register {offset:#x} was written while locked, or in the wrong width")
            }
            (0x37, Width::Bits8) => self.command(value as u8),
            (0x38, Width::Bits8) if value == 0x40 => self.transmit(),
            (0x3c, Width::Bits16) => self.interrupt_mask = value as u16,
            (0x3e, Width::Bits16) => self.events &= !(value as u16),
            (0x40, Width::Bits32) => self.tx_config = value & 0x0300_ffff,
            (0x44, Width::Bits32) => self.rx_config = value,
            (0x50, Width::Bits8) => self.unlocked = value == 0xc0,
            (0x70, Width::Bits32) => {
                assert_eq!(self.extended_window.1, 0, "extended registers busy");
                self.extended_value = value;
            }
            (0x74, Width::Bits32) => {
                assert_eq!(self.extended_window.1, 0, "extended registers busy");
                self.extended_window = (value, self.now + 10);
            }
            (0x80, Width::Bits32) => {
                let (_, done_at) = self.pcie_phy_window;
                assert_eq!(done_at, 0, "the PCIe side's PHY is busy");
                self.pcie_phy_window = (value, self.now + 10);
            }
            (0xb0, Width::Bits32) => {
                let address = ocp_address(value);
                let register = self.settings.ocp.get_mut(&address);
                let known = address == 0xd006 || register.is_some();
                assert!(known, "unknown MAC OCP register {address:#x}");
                let held = match register {
                    Some(register) if value & 1 << 31 != 0 => {
                        *register = value as u16;
                        *register
                    }
                    Some(register) => *register,
                    None => u16::from(self.variant) << 8,
                };
                self.mac_ocp = value & 0x7fff_0000 | u32::from(held);
            }
            (0xd0, Width::Bits8) => self.settings.saving = value as u8,
            (0xd3, Width::Bits8) => {
                assert_eq!(self.enabled, 0, "queues taken over while in use");
                self.settings.controller = value as u8;
            }
            (0xf0, Width::Bits32) => self.settings.gate = value,
            (0xb8, Width::Bits32) => self.phy_request(value),
            _ => panic!("the model has no register to write at {offset:#x}, {width:?}"),
        }
    }

    /// The list of `design.md` D8, with every other register that leads to
    /// the same places.
    fn refuse_what_must_never_be_written(offset: u16, width: Width, value: u32) {
        let last = offset + width.bytes() - 1;
        let touches = |from: u16, to: u16| offset <= to && last >= from;
        assert!(!touches(0x00, 0x07), "write to the MAC address");
        assert!(!touches(0x30, 0x33), "write to the flash register");
        assert!(!touches(0x51, 0x56), "write to a stored configuration byte");
        assert!(!touches(0x64, 0x6b), "write to configuration space");
        if touches(0x74, 0x77) {
            let address = value & 0xfff;
            assert!(
                matches!(
                    address,
                    0xb8 | 0xc0 | 0xc8 | 0xcc | 0xd0 | 0xdc | 0xe8 | 0x1b0 | 0x5f0
                ),
                "extended register {address:#x}, or the second MAC copy"
            );
            assert_eq!(value & 0x7fff_0000, 0, "another kind of extended register");
        }
        if touches(0x80, 0x83) {
            let address = value >> 16 & 0x7fff;
            assert!(
                matches!(address, 1 | 4 | 5 | 6 | 0x1d | 0x1e),
                "PCIe PHY register {address:#x}"
            );
        }
        assert!(!touches(0xdc, 0xdf), "write to the eFuse register");
        if touches(0x50, 0x50) {
            assert!(
                width == Width::Bits8 && matches!(value, 0x00 | 0xc0),
                "the lock register was sent a mode that reaches the EEPROM"
            );
        }
        if touches(0xb0, 0xb3) {
            let address = ocp_address(value);
            assert!(
                !(0xdd00..=0xdd03).contains(&address),
                "MAC OCP register {address:#x}, a door to the eFuse"
            );
            assert!(
                value & 1 << 31 == 0
                    || matches!(
                        address,
                        0xc094
                            | 0xc09e
                            | 0xd412
                            | 0xd420
                            | 0xe052
                            | 0xe056
                            | 0xe0d6
                            | 0xe63e
                            | 0xe8de
                    ),
                "write to MAC OCP register {address:#x}"
            );
        }
        if touches(0xb8, 0xbb) && value & 1 << 31 != 0 {
            let address = ocp_address(value);
            assert!(
                matches!(
                    address,
                    0xa400
                        | 0xa408
                        | 0xa412
                        | 0xa42c
                        | 0xa430
                        | 0xa436
                        | 0xa438
                        | 0xa442
                        | 0xa5d0
                        | 0xbcde
                ),
                "write to PHY register {address:#x}"
            );
        }
    }

    fn command(&mut self, value: u8) {
        if value & 0x10 != 0 {
            self.resetting_until = Some(self.now + self.faults.reset_takes);
            self.enabled = 0;
            self.unlocked = false;
            self.interrupt_mask = 0;
            self.events = 0;
            (self.tx_ring, self.rx_ring) = (0, 0);
            (self.tx_next, self.rx_next, self.rx_filled) = (0, 0, 0);
            self.tx_rewritten.clear();
            (self.tx_config, self.rx_config) = (0, 0);
            self.settings = ChipSettings {
                // Assumed: what was agreed with the chip's controller stays.
                controller: self.settings.controller,
                ..ChipSettings::after_reset()
            };
            return;
        }
        assert!(self.resetting_until.is_none(), "command during a reset");
        if value & 0x0c != 0 {
            assert!(self.bus_master, "traffic switched on without bus mastering");
            assert!(self.rx_max >= 1522 && self.tx_max > 0, "sizes not set");
            assert_eq!(self.rx_config & 0x01, 0, "every frame is accepted");
        }
        self.enabled = value & 0x0c;
    }

    fn phy_request(&mut self, value: u32) {
        assert!(self.phy_ready_at.is_none(), "PHY asked while busy");
        self.phy_window = value;
        self.phy_ready_at = Some(self.now + self.faults.phy_takes);
        if value & 1 << 31 == 0 || self.faults.phy_never_ready {
            return;
        }
        let address = ocp_address(value);
        let data = value as u16;
        match address {
            0xa436 => self.phy_word_index = data,
            0xa438 => {
                let index = self.phy_word_index;
                assert!(
                    matches!(index, 0x808a | 0x0811),
                    "write to PHY word {index:#x}"
                );
                self.phy_words.insert(index, data);
            }
            0xa400 if data & 0x8000 != 0 => {
                self.phy.insert(address, data & 0x7fff);
                self.phy_restarts_until = Some(self.now + 30_000);
            }
            _ => {
                self.phy.insert(address, data);
            }
        }
        if address == 0xa400 && data & 0x0200 != 0 {
            self.negotiated_at = Some(self.now + self.negotiation_time);
        }
    }

    fn transmit(&mut self) {
        if self.enabled & 0x04 == 0 || self.link().is_none() || self.faults.holds_transmit {
            return;
        }
        // One turn of the ring at most.
        for _ in 0..256 {
            let Entry { flags, address, .. } = self.entry(self.tx_ring, self.tx_next);
            let own_writing = self.tx_rewritten.get(&self.tx_next) == Some(&flags);
            if flags & OWN == 0 || own_writing && address == SPOILED_ADDRESS {
                return;
            }
            assert_eq!(flags & (FIRST | LAST), FIRST | LAST, "one entry per frame");
            let frame = self.memory.read_bytes(address, (flags & 0x3fff) as usize);
            self.sent.push_back(frame);
            self.counters.sent += 1;
            self.finish(self.tx_ring, self.tx_next, flags & !OWN);
            self.tx_next = Self::after(self.tx_next, flags);
            self.events |= 1 << 2;
        }
    }

    /// The chip knows a ring's end only by the mark.
    fn after(index: u64, flags: u32) -> u64 {
        if flags & END != 0 {
            0
        } else {
            index + 1
        }
    }

    fn can_receive(&mut self) -> bool {
        self.catch_up();
        let open = self.settings.gate & 1 << 19 == 0;
        open && self.enabled & 0x08 != 0
            && self.bus_master
            && self.link().is_some()
            && !self.faults.gone
    }

    fn passes_filter(&self, frame: &[u8]) -> bool {
        let accepts = |bit: u32| self.rx_config & 1 << bit != 0;
        match frame.get(..6) {
            _ if accepts(0) => true,
            None => false,
            Some([0xff, 0xff, 0xff, 0xff, 0xff, 0xff]) => accepts(3),
            // Only "all groups" is modelled, not the hash.
            Some(to) if to[0] & 1 != 0 => accepts(2) && self.groups == [u32::MAX; 2],
            Some(to) => accepts(1) && to == self.mac,
        }
    }

    fn store(&mut self, bytes: &[u8], flags: u32) -> Delivery {
        self.notice_what_came_back();
        let Entry {
            flags: entry,
            address,
            ..
        } = self.entry(self.rx_ring, self.rx_next);
        if entry & OWN == 0 {
            self.counters.lost += 1;
            self.events |= 1 << 4;
            return Delivery::Lost;
        }
        let room = (entry & 0x3fff) as usize;
        let bytes = &bytes[..bytes.len().min(room)];
        self.memory.write_bytes(address, bytes);
        let flags = flags & !(OWN | END) | entry & END;
        self.finish(self.rx_ring, self.rx_next, flags);
        self.rx_next = Self::after(self.rx_next, entry);
        self.rx_filled += 1;
        self.counters.stored += 1;
        self.events |= 1;
        Delivery::Stored
    }
}

/// The register an OCP window request names. Bits 16 to 30 hold half its
/// address; data bit 15 sits just below.
fn ocp_address(request: u32) -> u16 {
    (request >> 15) as u16 & !1
}

fn set_low(address: &mut u64, value: u32) {
    *address = *address & !0xffff_ffff | u64::from(value);
}

fn set_high(address: &mut u64, value: u32) {
    *address = *address & 0xffff_ffff | u64::from(value) << 32;
}

#[cfg(test)]
mod tests {
    use super::*;
    extern crate std;
    use std::panic::{catch_unwind, AssertUnwindSafe};

    fn refuses(offset: u16, width: Width, value: u32) -> bool {
        let model = Model::new();
        catch_unwind(AssertUnwindSafe(|| model.raw_write(offset, width, value))).is_err()
    }

    #[test]
    fn panics_on_the_never_written_list() {
        use Width::{Bits16, Bits32, Bits8};
        for byte in 0x00..0x06 {
            assert!(refuses(byte, Bits8, 0), "MAC byte {byte}");
        }
        assert!(refuses(0x00, Bits32, 0));
        assert!(refuses(0x04, Bits16, 0));
        assert!(refuses(0x30, Bits32, 0), "flash");
        assert!(refuses(0xdc, Bits32, 0), "eFuse");
        assert!(refuses(0x68, Bits32, 0), "configuration space");
        for copy in (0xe0..0xe8).chain(0xf0..0xf8) {
            assert!(refuses(0x74, Bits32, 1 << 31 | 0xf000 | copy), "MAC copy");
        }
        assert!(
            refuses(0x74, Bits32, 1 << 31 | 2 << 16 | 0xf0c8),
            "other kind"
        );
        assert!(!refuses(0x74, Bits32, 1 << 31 | 0xf0c8));
        assert!(refuses(0x80, Bits32, 1 << 31 | 2 << 16), "PCIe PHY");
        assert!(refuses(0x52, Bits8, 0), "stored configuration");
        // A wider write that only ends on a forbidden byte counts too.
        assert!(refuses(0x2e, Bits32, 0));
        for value in 0..=0xff {
            let allowed = matches!(value, 0x00 | 0xc0);
            assert_eq!(refuses(0x50, Bits8, value), !allowed, "lock {value:#x}");
        }
        let phy_write = |address: u32| 1 << 31 | address << 15;
        assert!(refuses(0xb8, Bits32, phy_write(0xa404)), "PHY ID");
        assert!(
            refuses(0xb8, Bits32, phy_write(0xa438)),
            "no PHY word chosen"
        );
        let model = Model::new();
        model.raw_write(0xb8, Bits32, phy_write(0xa436) | 0x801e);
        model.advance(20);
        model.raw_read(0xb8, Bits32);
        let patch = AssertUnwindSafe(|| model.raw_write(0xb8, Bits32, phy_write(0xa438)));
        assert!(catch_unwind(patch).is_err(), "PHY patch word");
        for door in [0xdd00, 0xdd02] {
            assert!(refuses(0xb0, Bits32, door << 15), "eFuse, reading");
        }
        assert!(refuses(0xb0, Bits32, phy_write(0xd006)), "MAC OCP");
        assert!(!refuses(0xb8, Bits32, phy_write(0xa400)));
    }

    #[test]
    fn panics_on_registers_it_does_not_know() {
        assert!(refuses(0x90, Width::Bits32, 0));
        assert!(refuses(0x3c, Width::Bits8, 0));
        let model = Model::new();
        let read = catch_unwind(AssertUnwindSafe(|| model.raw_read(0xdc, Width::Bits32)));
        assert!(read.is_err());
    }

    #[test]
    fn rings_need_the_lock_open_and_a_reset_forgets_them() {
        assert!(refuses(0x20, Width::Bits32, 0));
        let model = Model::new();
        model.raw_write(0x50, Width::Bits8, 0xc0);
        model.raw_write(0x24, Width::Bits32, 0x12);
        model.raw_write(0x20, Width::Bits32, 0x3456_7000);
        assert_eq!(model.0.borrow().tx_ring, 0x12_3456_7000);
        model.raw_write(0x37, Width::Bits8, 0x10);
        assert_eq!(model.raw_read(0x37, Width::Bits8), 0x10);
        model.advance(50);
        assert_eq!(model.raw_read(0x37, Width::Bits8), 0);
        assert_eq!(model.0.borrow().tx_ring, 0);
        assert!(!model.0.borrow().unlocked);
        assert_eq!(model.counters().resets, 1);
    }

    #[test]
    fn phy_answers_after_a_while() {
        let model = Model::new();
        model.raw_write(0xb8, Width::Bits32, 0xa404 << 15);
        assert_eq!(model.raw_read(0xb8, Width::Bits32) >> 31, 0);
        model.advance(20);
        let answer = model.raw_read(0xb8, Width::Bits32);
        assert_eq!((answer >> 31, answer & 0xffff), (1, 0x001c));

        model.raw_write(0xb8, Width::Bits32, 1 << 31 | 0xa408 << 15 | 0x01e1);
        assert_eq!(model.raw_read(0xb8, Width::Bits32) >> 31, 1);
        model.advance(20);
        assert_eq!(model.raw_read(0xb8, Width::Bits32) >> 31, 0);
        assert_eq!(model.phy_register(0xa408), Some(0x01e1));
    }

    #[test]
    fn faults_do_what_they_say() {
        let model = Model::new();
        model.set_faults(|f| f.reset_never_completes = true);
        model.raw_write(0x37, Width::Bits8, 0x10);
        model.advance(10_000_000);
        assert_eq!(model.raw_read(0x37, Width::Bits8), 0x10);

        let model = Model::new();
        model.set_faults(|f| f.phy_never_ready = true);
        model.raw_write(0xb8, Width::Bits32, 0xa404 << 15);
        model.advance(10_000_000);
        assert_eq!(model.raw_read(0xb8, Width::Bits32) >> 31, 0);

        model.set_faults(|f| f.gone = true);
        assert_eq!(model.raw_read(0x40, Width::Bits32), u32::MAX);
        assert_eq!(model.raw_read(0x6c, Width::Bits8), 0xff);

        let model = Model::new();
        model.0.borrow_mut().negotiated_at = Some(0);
        model.set_faults(|f| f.flaps_every = Some(1000));
        let mut seen = [false; 2];
        for _ in 0..4 {
            seen[(model.raw_read(0x6c, Width::Bits8) >> 1 & 1) as usize] = true;
            model.advance(999);
        }
        assert_eq!(seen, [true; 2]);
    }

    #[test]
    fn the_receive_filter_looks_at_the_destination() {
        let model = Model::new();
        let accepts = |config: u32, to: [u8; 6]| {
            let mut chip = model.0.borrow_mut();
            chip.rx_config = config;
            chip.groups = [u32::MAX; 2];
            chip.passes_filter(&to)
        };
        let other = [0x00, 0x00, 0x5e, 0x00, 0x53, 0x02];
        let group = [0x33, 0x33, 0, 0, 0, 1];
        assert!(accepts(0x02, MODEL_MAC) && !accepts(0x0c, MODEL_MAC));
        assert!(accepts(0x04, group) && !accepts(0x0a, group));
        assert!(accepts(0x08, [0xff; 6]) && !accepts(0x06, [0xff; 6]));
        assert!(accepts(0x01, other) && !accepts(0x0e, other));
        assert!(!model.0.borrow().passes_filter(&[1, 2, 3]));
    }

    #[test]
    fn interrupt_status_is_cleared_by_writing_ones() {
        let model = Model::left_running_by_firmware();
        let before = model.raw_read(0x3e, Width::Bits16);
        model.raw_write(0x3e, Width::Bits16, 0x0001);
        assert_eq!(model.raw_read(0x3e, Width::Bits16), before & !1);
    }

    #[test]
    fn a_frame_without_a_free_entry_is_lost_and_counted() {
        let model = Model::new();
        {
            let mut chip = model.0.borrow_mut();
            chip.rx_ring = MODEL_BUS + 4096;
            chip.enabled = 0x08;
            chip.settings.gate = 0;
            chip.bus_master = true;
            chip.negotiated_at = Some(0);
            chip.memory.write_word(MODEL_BUS + 4096, 0);
        }
        assert_eq!(model.deliver_raw(&[0; 64], 0), Delivery::Lost);
        assert_eq!(model.counters().lost, 1);
        assert_ne!(model.raw_read(0x3e, Width::Bits16) & 1 << 4, 0);
    }

    #[test]
    fn memory_outside_the_block_is_out_of_reach() {
        let model = Model::new();
        let chip = model.0.borrow();
        let reach = |bus, length| {
            catch_unwind(AssertUnwindSafe(|| chip.memory.at(bus, length).is_null())).is_ok()
        };
        assert!(reach(MODEL_BUS, BLOCK_SIZE));
        assert!(!reach(MODEL_BUS, BLOCK_SIZE + 1));
        assert!(!reach(MODEL_BUS - 1, 1));
        assert!(!reach(0, 4));
        assert!(!reach(u64::MAX, 4));
    }

    #[test]
    fn without_coherence_neither_side_sees_the_other_unasked() {
        for cache in [Cache::Coherent, Cache::Kept, Cache::Evicting] {
            let model = Model::new();
            model.set_cache(cache);
            let mut chip = model.0.borrow_mut();
            let at = MODEL_BUS + 64;
            let cached = chip.memory.start.as_ptr().wrapping_add(64).cast::<u32>();
            // SAFETY: inside the allocation, aligned, and nobody else's.
            unsafe { cached.write_volatile(7) };
            let sees = |chip: &Chip| chip.memory.read_word(at) == 7;
            assert_eq!(sees(&chip), cache == Cache::Coherent);
            chip.barrier();
            assert_eq!(sees(&chip), cache != Cache::Kept);
            chip.memory.write_back(64, 64);
            assert!(sees(&chip));
            chip.memory.write_word(at, 8);
            let as_cpu = chip.memory.read_word_as_cpu(at);
            assert_eq!(as_cpu == 8, cache == Cache::Coherent);
            // Not changed by the CPU, so not written over the chip's.
            chip.memory.write_back(64, 64);
            assert_eq!(chip.memory.read_word(at), 8);
            assert_eq!(chip.memory.read_word_as_cpu(at), 8);
        }
    }

    #[test]
    #[should_panic(expected = "bus mastering before the reset")]
    fn bus_mastering_before_the_reset_is_refused() {
        let model = Model::left_running_by_firmware();
        model.set_bus_master(false);
        model.set_bus_master(true);
    }
}
