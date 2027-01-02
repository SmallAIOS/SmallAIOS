// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The one block of memory the chip may use, and its layout.
//!
//! Two rings of 256 descriptors, then one 2 KiB buffer per descriptor. The
//! caller hands the block in with its bus address; nothing here works a bus
//! address out from a pointer. The chip can change this memory at any time,
//! so every access is volatile and received bytes are copied out once.
//!
//! # A chip that does not see the CPU's caches
//!
//! Whether it does is not known for the board after UEFI, so the driver does
//! not count on it. What it hands over is written to memory first, and what it
//! reads back is read from memory ([`super::regs::Registers::to_memory`]).
//! Four ring entries share a line of the cache, and only whole lines go to
//! memory. So the CPU never changes a line in which the chip still owns an
//! entry: its copy would wipe out what the chip has written there meanwhile.

use core::mem::{offset_of, size_of};
use core::ptr::NonNull;

use super::regs::{RingAddress, RX_BUFFER_SIZE};

/// Descriptors per ring. main.c:66
pub const RING_ENTRIES: usize = 256;
/// Bytes per frame buffer.
pub const BUFFER_SIZE: usize = RX_BUFFER_SIZE as usize;

/// Bytes in a line of the CPU's cache. See [`cache_fits`].
pub const LINE_BYTES: usize = 64;
/// Ring entries in such a line.
pub(crate) const LINE_ENTRIES: usize = LINE_BYTES / size_of::<Descriptor>();

/// Whether the CPU's caches work in the lines this layout is made for, from
/// its cache type register (`CTR_EL0`). No line may be longer, in any cache;
/// "not said" counts as longer.
pub const fn cache_fits(ctr_el0: u64) -> bool {
    let smallest = 4u64 << (ctr_el0 >> 16 & 0xf);
    let largest_written = ctr_el0 >> 24 & 0xf;
    smallest <= LINE_BYTES as u64
        && largest_written != 0
        && 4 << largest_written <= LINE_BYTES as u64
}

const RING_BYTES: usize = RING_ENTRIES * size_of::<Descriptor>();
const TX_RING: usize = 0;
const RX_RING: usize = TX_RING + RING_BYTES;
const TX_BUFFERS: usize = RX_RING + RING_BYTES;
const RX_BUFFERS: usize = TX_BUFFERS + RING_ENTRIES * BUFFER_SIZE;

/// Bytes the driver needs: about 1 MiB.
pub const BLOCK_SIZE: usize = RX_BUFFERS + RING_ENTRIES * BUFFER_SIZE;
/// Alignment of the block, both as the CPU and as the chip sees it.
pub const BLOCK_ALIGN: usize = 4096;

/// Descriptor bits. main.c:484
pub(crate) const OWN: u32 = 1 << 31;
pub(crate) const END_OF_RING: u32 = 1 << 30;
pub(crate) const FIRST: u32 = 1 << 29;
pub(crate) const LAST: u32 = 1 << 28;
/// Bytes in the buffer, for received frames with the four check bytes at the
/// end. main.c:4630
pub(crate) const LENGTH: u32 = 0x3fff;

/// One ring entry as the chip reads it, little-endian. main.c:551
#[repr(C)]
struct Descriptor {
    flags: u32,
    /// VLAN and checksum requests. We make none.
    options: u32,
    address_low: u32,
    address_high: u32,
}

/// Stops the build unless the layout is what the chip expects: 16 bytes per
/// entry with no gaps, rings on 256-byte boundaries, buffers whose size fits
/// the descriptor's length field.
///
/// The driver's own layout passes:
///
/// ```
/// use smallaios_net::rtl8168::memory::check_layout;
/// const _: () = check_layout(16, &[0, 4096], 2048);
/// ```
///
/// Entries 256 bytes apart (the mistake in the driver this one replaces), a
/// ring off its boundary, and a buffer the chip cannot describe do not build:
///
/// ```compile_fail,E0080
/// use smallaios_net::rtl8168::memory::check_layout;
/// const _: () = check_layout(256, &[0, 65536], 2048);
/// ```
///
/// ```compile_fail,E0080
/// use smallaios_net::rtl8168::memory::check_layout;
/// const _: () = check_layout(16, &[0, 4096 + 128], 2048);
/// ```
///
/// ```compile_fail,E0080
/// use smallaios_net::rtl8168::memory::check_layout;
/// const _: () = check_layout(16, &[0, 4096], 16384);
/// ```
pub const fn check_layout(entry_size: usize, rings: &[usize], buffer_size: usize) {
    assert!(entry_size == 16, "a descriptor is 16 bytes");
    let mut i = 0;
    while i < rings.len() {
        assert!(
            rings[i].is_multiple_of(RingAddress::ALIGN as usize),
            "a ring starts on a 256-byte boundary"
        );
        i += 1;
    }
    assert!(
        buffer_size <= LENGTH as usize && buffer_size.is_multiple_of(8),
        "the buffer size fits the length field and is a multiple of 8"
    );
}

const _: () = check_layout(size_of::<Descriptor>(), &[TX_RING, RX_RING], BUFFER_SIZE);
const _: () = assert!(offset_of!(Descriptor, address_low) == 8);
const _: () = assert!(LINE_ENTRIES == 4 && BUFFER_SIZE.is_multiple_of(LINE_BYTES));
const _: () = assert!(BLOCK_ALIGN.is_multiple_of(RingAddress::ALIGN as usize));

/// Why a block cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockError {
    /// Shorter than [`BLOCK_SIZE`].
    TooShort,
    /// Pointer or bus address not a multiple of [`BLOCK_ALIGN`].
    Misaligned,
    /// The bus addresses run past the end of the address space.
    Wraps,
}

/// Which half of the block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ring {
    Transmit,
    Receive,
}

/// A part of the block, for [`super::regs::Registers::to_memory`]. Only the
/// block makes them, so they lie inside it. They begin and end with a line of
/// the cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shared {
    start: NonNull<u8>,
    length: usize,
}

impl Shared {
    pub const fn start(&self) -> NonNull<u8> {
        self.start
    }

    pub const fn length(&self) -> usize {
        self.length
    }
}

/// Memory shared with the chip.
pub struct DmaBlock {
    start: NonNull<u8>,
    bus: u64,
    tx_ring: RingAddress,
    rx_ring: RingAddress,
    /// Each entry given to the chip, in order. No other look at the block
    /// shows in which order that happens.
    #[cfg(test)]
    pub(crate) given: alloc::vec::Vec<(Ring, usize)>,
}

// SAFETY: the block is owned (see `new`), so it may move to another core.
unsafe impl Send for DmaBlock {}

impl DmaBlock {
    /// Take over `length` bytes at `start`, which the chip reaches at `bus`.
    ///
    /// # Safety
    ///
    /// `start` must be valid for reads and writes of `length` bytes for as
    /// long as the chip may use the block, which can be longer than this
    /// value lives. Nothing but the chip and the returned value may access
    /// it. `bus` must be the address at which the chip reaches `start`.
    pub unsafe fn new(start: NonNull<u8>, bus: u64, length: usize) -> Result<Self, BlockError> {
        if length < BLOCK_SIZE {
            return Err(BlockError::TooShort);
        }
        if !start.addr().get().is_multiple_of(BLOCK_ALIGN)
            || !bus.is_multiple_of(BLOCK_ALIGN as u64)
        {
            return Err(BlockError::Misaligned);
        }
        if bus.checked_add(BLOCK_SIZE as u64).is_none() {
            return Err(BlockError::Wraps);
        }
        let ring = |offset: usize| RingAddress::new(bus + offset as u64);
        Ok(Self {
            start,
            bus,
            tx_ring: ring(TX_RING).ok_or(BlockError::Misaligned)?,
            rx_ring: ring(RX_RING).ok_or(BlockError::Misaligned)?,
            #[cfg(test)]
            given: alloc::vec::Vec::new(),
        })
    }

    /// Bus addresses of the transmit and the receive ring.
    pub(crate) const fn rings(&self) -> (RingAddress, RingAddress) {
        (self.tx_ring, self.rx_ring)
    }

    /// Fill the block with zeros: no entry is the chip's, and no address is
    /// left from whoever used the memory before.
    pub(crate) fn clear(&mut self) {
        for offset in (0..BLOCK_SIZE).step_by(8) {
            // SAFETY: inside the block and aligned.
            unsafe {
                self.start
                    .as_ptr()
                    .add(offset)
                    .cast::<u64>()
                    .write_volatile(0)
            };
        }
    }

    pub(crate) const fn whole(&self) -> Shared {
        Shared {
            start: self.start,
            length: BLOCK_SIZE,
        }
    }

    /// The line of the cache that holds an entry, and three others.
    pub(crate) fn line_of(&self, ring: Ring, index: usize) -> Shared {
        let first = (index % RING_ENTRIES) & !(LINE_ENTRIES - 1);
        self.part(
            Self::ring_offset(ring) + first * size_of::<Descriptor>(),
            LINE_BYTES,
        )
    }

    /// The first `length` bytes of an entry's buffer, in whole lines.
    pub(crate) fn buffer(&self, ring: Ring, index: usize, length: usize) -> Shared {
        let length = length.min(BUFFER_SIZE).next_multiple_of(LINE_BYTES);
        self.part(Self::buffer_offset(ring, index), length)
    }

    fn part(&self, offset: usize, length: usize) -> Shared {
        // SAFETY: both callers stay inside the block.
        let start = unsafe { self.start.add(offset) };
        Shared { start, length }
    }

    const fn ring_offset(ring: Ring) -> usize {
        match ring {
            Ring::Transmit => TX_RING,
            Ring::Receive => RX_RING,
        }
    }

    /// Offset of an entry's buffer. Any index stays inside the block.
    const fn buffer_offset(ring: Ring, index: usize) -> usize {
        let buffers = match ring {
            Ring::Transmit => TX_BUFFERS,
            Ring::Receive => RX_BUFFERS,
        };
        buffers + (index % RING_ENTRIES) * BUFFER_SIZE
    }

    fn entry(&self, ring: Ring, index: usize) -> *mut Descriptor {
        let offset = Self::ring_offset(ring) + (index % RING_ENTRIES) * size_of::<Descriptor>();
        // SAFETY: the offset lies inside the block `new` was promised.
        unsafe { self.start.as_ptr().add(offset).cast() }
    }

    /// The flag word of an entry, read once.
    pub(crate) fn flags(&self, ring: Ring, index: usize) -> u32 {
        // SAFETY: `entry` is inside the block and aligned; volatile because
        // the chip writes it.
        u32::from_le(unsafe { (&raw const (*self.entry(ring, index)).flags).read_volatile() })
    }

    /// Write an entry's flag word, with the end mark where it belongs.
    pub(crate) fn set_flags(&mut self, ring: Ring, index: usize, flags: u32) {
        #[cfg(test)]
        if flags & OWN != 0 {
            self.given.push((ring, index));
        }
        let end = if index % RING_ENTRIES == RING_ENTRIES - 1 {
            END_OF_RING
        } else {
            0
        };
        // SAFETY: as in `flags`.
        unsafe {
            (&raw mut (*self.entry(ring, index)).flags).write_volatile((flags | end).to_le());
        }
    }

    /// Write everything but the flag word. The address always comes from our
    /// own layout, never from what the entry holds.
    pub(crate) fn set_address(&mut self, ring: Ring, index: usize) {
        let bus = self.bus + Self::buffer_offset(ring, index) as u64;
        let entry = self.entry(ring, index);
        // SAFETY: as in `flags`.
        unsafe {
            (&raw mut (*entry).options).write_volatile(0);
            (&raw mut (*entry).address_low).write_volatile((bus as u32).to_le());
            (&raw mut (*entry).address_high).write_volatile(((bus >> 32) as u32).to_le());
        }
    }

    fn buffer_word(&self, ring: Ring, index: usize, word: usize) -> *mut u64 {
        let offset = Self::buffer_offset(ring, index) + (word * 8) % BUFFER_SIZE;
        // SAFETY: the offset lies inside the block and is a multiple of 8.
        unsafe { self.start.as_ptr().add(offset).cast() }
    }

    /// Copy the start of a receive buffer into `frame`, reading each byte of
    /// shared memory once. At most one buffer's worth is copied.
    pub(crate) fn copy_out(&self, index: usize, frame: &mut [u8]) {
        for (word, bytes) in frame.chunks_mut(8).take(BUFFER_SIZE / 8).enumerate() {
            // SAFETY: `buffer_word` is inside the block and aligned.
            let value = unsafe { self.buffer_word(Ring::Receive, index, word).read_volatile() };
            bytes.copy_from_slice(&value.to_ne_bytes()[..bytes.len()]);
        }
    }

    /// Copy `frame` into a transmit buffer and fill up to `padded` bytes with
    /// zeros, so nothing of an earlier frame goes out.
    pub(crate) fn copy_in(&mut self, index: usize, frame: &[u8], padded: usize) {
        let words = frame.len().max(padded).div_ceil(8).min(BUFFER_SIZE / 8);
        let mut chunks = frame.chunks(8);
        for word in 0..words {
            let mut value = [0u8; 8];
            if let Some(bytes) = chunks.next() {
                value[..bytes.len()].copy_from_slice(bytes);
            }
            // SAFETY: `buffer_word` is inside the block and aligned.
            unsafe {
                self.buffer_word(Ring::Transmit, index, word)
                    .write_volatile(u64::from_ne_bytes(value));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_is_what_the_chip_expects() {
        assert_eq!(size_of::<Descriptor>(), 16);
        assert_eq!(RING_BYTES, 4096);
        assert_eq!(TX_RING % 256, 0);
        assert_eq!(RX_RING % 256, 0);
        assert_eq!(BLOCK_SIZE, 2 * 4096 + 512 * 2048);
    }

    #[test]
    fn only_caches_with_short_lines_will_do() {
        // Cortex-A72 and A78AE: 64 bytes, and never more than 64 at once.
        assert!(cache_fits(0x8444_c004));
        assert!(cache_fits(0x9444_c004));
        assert!(cache_fits(0x8443_c004), "shorter steps do no harm");
        assert!(!cache_fits(0x8445_c004), "steps of 128 bytes");
        assert!(!cache_fits(0x8544_c004), "writes 128 bytes at once");
        assert!(!cache_fits(0x8044_c004), "does not say");
    }

    #[test]
    fn no_index_leaves_the_block() {
        for ring in [Ring::Transmit, Ring::Receive] {
            for index in [0, 255, 256, usize::MAX] {
                let buffer = DmaBlock::buffer_offset(ring, index);
                assert!(buffer >= TX_BUFFERS);
                assert!(buffer + BUFFER_SIZE <= BLOCK_SIZE);
            }
        }
    }

    #[test]
    fn unusable_blocks_are_refused() {
        // Never dereferenced: `new` only looks at the numbers.
        let at = |address: usize| NonNull::new(core::ptr::without_provenance_mut(address)).unwrap();
        // SAFETY: the blocks are refused, or dropped without an access.
        let make = |start, bus, length| unsafe { DmaBlock::new(at(start), bus, length) }.err();
        assert_eq!(make(4096, 0x8_0000_0000, BLOCK_SIZE), None);
        let short = make(4096, 0, BLOCK_SIZE - 1);
        assert_eq!(short, Some(BlockError::TooShort));
        assert_eq!(make(4352, 0, BLOCK_SIZE), Some(BlockError::Misaligned));
        assert_eq!(make(4096, 256, BLOCK_SIZE), Some(BlockError::Misaligned));
        let end = make(4096, !4095, BLOCK_SIZE);
        assert_eq!(end, Some(BlockError::Wraps));
    }
}
