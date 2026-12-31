// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The one region of memory for everything the GPU or its firmware may read
//! or write (design decision 7), with a guard band on each side.
//!
//! Nothing here can give memory back: after a firmware that timed out, nobody
//! knows whether it still writes. So [`Region`] and [`Piece`] can be neither
//! freed nor cloned, and a piece is handed out once.
//!
//! The guards hold a pattern that depends on the address. A change means that
//! something wrote where it should not. No change proves nothing.
//!
//! The CPU looks through its caches, and may see its own old copy of memory
//! that the GPU changed. So `steps::check_guards` cleans and invalidates the
//! guards' lines before it looks. That never writes over what the GPU did:
//! only a line that the CPU changed is written, the CPU changes the guards
//! once, in [`Region::new`], and the first check, after step 1, writes those
//! lines out long before the GPU gets an address. From then on they are clean.

use core::marker::PhantomData;
use core::ops::Range;

use super::regs;

const MIB: u64 = 1 << 20;
pub(super) const PAGE: u64 = 4096;
pub const SIZE: u64 = regs::REGION_MIB * MIB;
const GUARD: u64 = regs::GUARD_MIB * MIB;
const ALIGN: u64 = regs::REGION_ALIGN_MIB * MIB;

/// Bytes to ask UEFI for: enough wherever the pages begin. What the alignment
/// leaves over makes the guards longer.
pub const ASK: u64 = GUARD + SIZE + GUARD + ALIGN - PAGE;

/// Where everything is: guard, region, guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layout {
    start: u64,
    base: u64,
    /// The first byte after the second guard.
    end: u64,
}

impl Layout {
    /// Fit the region into `length` bytes at `start`, all of them below
    /// `below`.
    fn new(start: u64, length: u64, below: u64) -> Result<Self, &'static str> {
        let end = start.checked_add(length).ok_or("the memory has no end")?;
        if start == 0 || !start.is_multiple_of(PAGE) || !length.is_multiple_of(PAGE) {
            return Err("the memory is not whole pages");
        }
        if end > below {
            return Err("the memory lies too high for the GPU");
        }
        // Neither can overflow: both are far below `end` or refused here.
        if length < ASK {
            return Err("the memory is too small");
        }
        let base = (start + GUARD).next_multiple_of(ALIGN);
        Ok(Self { start, base, end })
    }

    /// Start and end of both guards.
    fn guards(&self) -> [(u64, u64); 2] {
        [(self.start, self.base), (self.base + SIZE, self.end)]
    }
}

/// What a guard holds at this address, which is a multiple of 8. Neither all
/// zeros nor all ones in any byte that is the same everywhere.
fn pattern(address: u64) -> u64 {
    address.rotate_left(32) ^ u64::from_be_bytes(*b"GPUGUARD")
}

/// The memory for the GPU. Exists once, until the next boot.
#[derive(Debug)]
pub struct Region {
    layout: Layout,
    /// How much of the region was handed out, from its start.
    used: u64,
    /// Until they were taken.
    start: Option<OneStart>,
    pmu_start: Option<OnePmuStart>,
    channel: Option<OneChannel>,
    graphics_channel: Option<OneChannel>,
}

/// The right to start NVIDIA's signed loader (ACR), which runs once in a power
/// cycle. It is here because the region is what exists once in a boot, however
/// often the steps are done; so there is no second start, whatever became of
/// the first.
#[derive(Debug)]
pub struct OneStart(());

/// The same for the PMU's program.
#[derive(Debug)]
pub struct OnePmuStart(());

/// The right to submit a runlist with a channel. There are two in a boot, one
/// for the copy engine and one for the graphics engine, and no second try.
#[derive(Debug)]
pub struct OneChannel(());

/// A part of the region that belongs to one use. Or memory above it, which the
/// GPU may only read: see [`High`] and [`Window`].
#[derive(Debug)]
pub struct Piece {
    address: u64,
    length: u64,
    read_only: bool,
}

/// Memory of this module's, so mapped as ordinary memory: what cache
/// maintenance is done for. Says nothing about whether the GPU may have it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ours {
    start: u64,
    length: u64,
}

impl Ours {
    pub const fn start(&self) -> u64 {
        self.start
    }
    pub const fn length(&self) -> u64 {
        self.length
    }
}

impl Piece {
    pub const fn memory(&self) -> Ours {
        Ours {
            start: self.address,
            length: self.length,
        }
    }
    pub const fn address(&self) -> u64 {
        self.address
    }
    pub const fn length(&self) -> u64 {
        self.length
    }

    /// The GPU may never write there.
    pub(super) const fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// To fill it, before the GPU gets its address.
    pub(super) fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: ours alone, since a piece is handed out once and this
        // borrows it. `Region::new` was told that it is mapped and writable.
        unsafe { core::slice::from_raw_parts_mut(self.address as *mut u8, self.length as usize) }
    }

    /// Write one little-endian word, also while the GPU knows this memory.
    /// Then clean it. Nothing is written, and `None`, if it is not a word of
    /// this piece.
    pub(super) fn put(&mut self, at: usize, word: u32) -> Option<()> {
        let end = at.checked_add(4)?;
        if !at.is_multiple_of(4) || end as u64 > self.length {
            return None;
        }
        // SAFETY: inside this piece, which is mapped, writable and aligned to
        // a page. Volatile, because the GPU may read it.
        unsafe { ((self.address as usize + at) as *mut u32).write_volatile(word.to_le()) };
        Some(())
    }

    /// A part of it, to clean and invalidate only that. Rounded to pieces of
    /// 64 bytes, so that no cache line is shared with what is beside it.
    pub(super) fn part(&self, at: usize, length: usize) -> Option<Ours> {
        const LINE: u64 = 64;
        let end = at.checked_add(length)? as u64;
        let start = at as u64 / LINE * LINE;
        (end <= self.length).then(|| Ours {
            start: self.address + start,
            length: end.next_multiple_of(LINE) - start,
        })
    }

    pub(super) const fn view(&self) -> View<'_> {
        View {
            start: self.address as *const u8,
            length: self.length as usize,
            memory: PhantomData,
        }
    }
}

/// A look at memory that the GPU may write at any time. Clean and invalidate
/// it first.
#[derive(Debug, Clone, Copy)]
pub(super) struct View<'a> {
    start: *const u8,
    length: usize,
    memory: PhantomData<&'a u8>,
}

impl View<'_> {
    pub const fn length(&self) -> usize {
        self.length
    }

    /// One byte. Never put a number together from these: see [`Self::word`].
    pub fn byte(&self, at: usize) -> Option<u8> {
        // SAFETY: inside the memory this view was made of. Volatile, because
        // the GPU may write it.
        let found = (at < self.length).then(|| unsafe { self.start.add(at).read_volatile() });
        self.was_read(at);
        found
    }

    /// The first byte from `at` on that is not as wanted. One that is not in
    /// this memory is not, either.
    pub fn difference(&self, at: usize, wanted: &[u8]) -> Option<usize> {
        for (at, wanted) in (at..).step_by(8).zip(wanted.chunks(8)) {
            // Eight bytes at once, where they lie well. What is different is
            // told from what was read: in a second look it could be gone.
            let place = self.start.wrapping_add(at).cast::<u64>();
            let inside = at.checked_add(8).is_some_and(|end| end <= self.length);
            if let (Ok(eight), true, true) = (wanted.try_into(), inside, place.is_aligned()) {
                // SAFETY: inside this memory and aligned. Volatile as above.
                let found = unsafe { place.read_volatile() };
                self.was_read(at);
                let other = (found ^ u64::from_ne_bytes(eight)).to_le();
                if other != 0 {
                    return Some(at + other.trailing_zeros() as usize / 8);
                }
                continue;
            }
            let mut each = (at..).zip(wanted);
            if let Some((at, _)) = each.find(|(at, byte)| self.byte(*at) != Some(**byte)) {
                return Some(at);
            }
        }
        None
    }

    /// The first byte of a range that is not zero, or not in this memory.
    pub fn not_zero(&self, range: Range<usize>) -> Option<usize> {
        let zeros = [0; PAGE as usize];
        let parts = range.clone().step_by(zeros.len());
        parts
            .map(|at| (at, &zeros[..zeros.len().min(range.end - at)]))
            .find_map(|(at, zeros)| self.difference(at, zeros))
    }

    /// The little-endian word at a byte. None if it does not lie at a multiple
    /// of 4.
    ///
    /// **One read of 32 bits, never four of a byte:** the GPU may write the word
    /// at this moment, as it does with a mark that is waited for. An aligned
    /// read gives the word before or after that; bytes one by one can give some
    /// of each, a number that never was in memory. On the board, on 2026-12-30,
    /// a good launch failed by that. So there is no way here to read a word that
    /// is not aligned.
    pub fn word(&self, at: usize) -> Option<u32> {
        let place = self.start.wrapping_add(at).cast::<u32>();
        let inside = at.checked_add(4).is_some_and(|end| end <= self.length);
        // SAFETY: inside this memory and aligned. Volatile as above.
        let found =
            (inside && place.is_aligned()).then(|| u32::from_le(unsafe { place.read_volatile() }));
        self.was_read(at);
        found
    }

    /// The little-endian eight bytes at a byte. None if they do not lie at a
    /// multiple of 8.
    pub fn long(&self, at: usize) -> Option<u64> {
        let place = self.start.wrapping_add(at).cast::<u64>();
        let inside = at.checked_add(8).is_some_and(|end| end <= self.length);
        // SAFETY: inside this memory and aligned. Volatile as above.
        let found =
            (inside && place.is_aligned()).then(|| u64::from_le(unsafe { place.read_volatile() }));
        self.was_read(at);
        found
    }

    /// Here a test writes, as the GPU could between two reads.
    #[cfg(not(test))]
    #[inline(always)]
    fn was_read(&self, _: usize) {}

    #[cfg(test)]
    fn was_read(&self, at: usize) {
        tests::write_after_a_read((self.start as usize).wrapping_add(at));
    }
}

#[cfg(test)]
impl<'a> View<'a> {
    pub const fn of(bytes: &'a [u8]) -> Self {
        Self {
            start: bytes.as_ptr(),
            length: bytes.len(),
            memory: PhantomData,
        }
    }
}

impl Region {
    /// Set up the region in `length` bytes at `start`, at least [`ASK`]: all
    /// zeros, with the guards around it. On an error nothing was written.
    ///
    /// # Safety
    /// The memory must be mapped at its own address, writable, used by
    /// nothing else, and never be given back.
    pub unsafe fn new(start: u64, length: u64) -> Result<Self, &'static str> {
        let layout = Layout::new(start, length, regs::REGION_BELOW)?;
        // SAFETY: as the caller promises.
        Ok(unsafe { Self::prepare(layout) })
    }

    /// Whether [`Region::new`] would accept this memory. Touches nothing.
    pub fn check(start: u64, length: u64) -> Result<(), &'static str> {
        Layout::new(start, length, regs::REGION_BELOW).map(drop)
    }

    /// # Safety
    /// As for [`Region::new`].
    unsafe fn prepare(layout: Layout) -> Self {
        // SAFETY: inside the memory the caller gives us. The addresses of the
        // guards are multiples of 4096.
        unsafe {
            core::ptr::write_bytes(layout.base as *mut u8, 0, SIZE as usize);
            for (start, end) in layout.guards() {
                for address in (start..end).step_by(8) {
                    (address as *mut u64).write_volatile(pattern(address));
                }
            }
        }
        Self {
            layout,
            used: 0,
            start: Some(OneStart(())),
            pmu_start: Some(OnePmuStart(())),
            channel: Some(OneChannel(())),
            graphics_channel: Some(OneChannel(())),
        }
    }

    /// The first caller gets it, and nobody after that.
    pub(super) const fn take_start(&mut self) -> Option<OneStart> {
        self.start.take()
    }

    pub(super) const fn take_pmu_start(&mut self) -> Option<OnePmuStart> {
        self.pmu_start.take()
    }

    /// For the first copy.
    pub(super) const fn take_channel(&mut self) -> Option<OneChannel> {
        self.channel.take()
    }

    /// For the graphics engine.
    pub(super) const fn take_graphics_channel(&mut self) -> Option<OneChannel> {
        self.graphics_channel.take()
    }

    /// The memory behind all that was handed out. It is nobody's, so it stays
    /// zero.
    pub(super) const fn rest(&self) -> Ours {
        let left = SIZE - self.used;
        let watched = regs::WATCHED_MIB * MIB;
        Ours {
            start: self.layout.base + self.used,
            length: if left < watched { left } else { watched },
        }
    }

    /// Address of the first byte there that is not zero, as the CPU sees it:
    /// clean and invalidate it first.
    pub(super) fn rest_change(&self) -> Option<u64> {
        let Ours { start, length } = self.rest();
        let view = View {
            start: start as *const u8,
            length: length as usize,
            memory: PhantomData,
        };
        let changed = view.not_zero(0..view.length)?;
        Some(start + changed as u64)
    }

    /// The first byte of the region.
    pub const fn base(&self) -> u64 {
        self.layout.base
    }

    /// First byte, and first byte after it, guards included. Nothing else may
    /// lie in there.
    pub const fn span(&self) -> (u64, u64) {
        (self.layout.start, self.layout.end)
    }

    /// The two guards.
    pub fn guards(&self) -> [Ours; 2] {
        self.layout.guards().map(|(start, end)| Ours {
            start,
            length: end - start,
        })
    }

    /// Address of the first byte in a guard that has changed, as the CPU sees
    /// it: clean and invalidate the guards first.
    pub fn first_change(&self) -> Option<u64> {
        self.guards().iter().find_map(changed)
    }

    /// Hand out the next `bytes`, whole pages, at a multiple of `align`, which
    /// is a power of two of at least a page and at most 2 MiB. They are zero
    /// and never handed out again.
    pub fn take(&mut self, bytes: u64, align: u64) -> Option<Piece> {
        if bytes == 0 || !align.is_power_of_two() || !(PAGE..=ALIGN).contains(&align) {
            return None;
        }
        let length = bytes.checked_next_multiple_of(PAGE)?;
        let offset = self.used.next_multiple_of(align);
        let end = offset.checked_add(length).filter(|end| *end <= SIZE)?;
        self.used = end;
        Some(Piece {
            address: self.layout.base + offset,
            length,
            read_only: false,
        })
    }
}

/// Bytes of the source of the first copy, with what lies before and behind the
/// data.
pub(super) const SOURCE: u64 = 3 * regs::COPY_BYTES as u64;
const HIGH_GUARD: u64 = regs::HIGH_GUARD_KIB << 10;
/// Bytes of high memory to ask UEFI for: guard, source, guard.
pub const HIGH_ASK: u64 = HIGH_GUARD + SOURCE + HIGH_GUARD;

/// Memory above the region's limit, for one question: whether the GPU can read
/// there. It holds the source of one copy, which the GPU's page tables may show
/// it read-only and in no other way, so a wrong address there can read but not
/// write. With a guard on each side, as the region has.
#[derive(Debug)]
pub struct High {
    start: u64,
    source: Option<Piece>,
}

impl High {
    /// Whether [`High::new`] would accept this memory. Touches nothing.
    pub fn check(start: u64, length: u64) -> Result<(), &'static str> {
        if !start.is_multiple_of(PAGE) || !length.is_multiple_of(PAGE) {
            return Err("the high memory is not whole pages");
        }
        if length < HIGH_ASK {
            return Err("the high memory is too small");
        }
        if start < regs::REGION_BELOW {
            return Err("the high memory is not high");
        }
        let end = start.checked_add(length);
        if end.is_none_or(|end| end > 1 << regs::MEMORY_BITS) {
            return Err("the high memory lies too high for an entry");
        }
        Ok(())
    }

    /// Set it up, guards included. On an error nothing was written.
    ///
    /// # Safety
    /// As for [`Region::new`].
    pub unsafe fn new(start: u64, length: u64) -> Result<Self, &'static str> {
        Self::check(start, length)?;
        let high = Self {
            start,
            source: Some(Piece {
                address: start + HIGH_GUARD,
                length: SOURCE,
                read_only: true,
            }),
        };
        for guard in high.guards() {
            for address in (guard.start..guard.start + guard.length).step_by(8) {
                // SAFETY: inside the memory the caller gives us, aligned.
                unsafe { (address as *mut u64).write_volatile(pattern(address)) };
            }
        }
        Ok(high)
    }

    pub fn guards(&self) -> [Ours; 2] {
        [self.start, self.start + HIGH_GUARD + SOURCE].map(|start| Ours {
            start,
            length: HIGH_GUARD,
        })
    }

    /// First byte, and first byte after it, guards included.
    pub const fn span(&self) -> (u64, u64) {
        (self.start, self.start + HIGH_ASK)
    }

    /// The first changed byte in a guard, as [`Region::first_change`].
    pub fn first_change(&self) -> Option<u64> {
        self.guards().iter().find_map(changed)
    }

    /// The source, for the first caller.
    pub(super) const fn take_source(&mut self) -> Option<Piece> {
        self.source.take()
    }
}

/// Bytes of the window with weights, and what to ask UEFI for: guard, weights,
/// guard.
pub const WINDOW: u64 = regs::WINDOW_PAGES * PAGE;
pub const WINDOW_ASK: u64 = HIGH_GUARD + WINDOW + HIGH_GUARD;

/// Memory above the region's limit for the weights of a model, which is far
/// larger than the region. As with [`High`] the GPU's page tables may show it
/// read-only and in no other way, and there is a guard on each side.
#[derive(Debug)]
pub struct Window {
    start: u64,
    length: u64,
    weights: Option<Piece>,
}

impl Window {
    /// Whether [`Window::new`] would accept this memory. Touches nothing. A test
    /// may have less than [`WINDOW_ASK`].
    pub fn check(start: u64, length: u64) -> Result<(), &'static str> {
        if !start.is_multiple_of(PAGE) || !length.is_multiple_of(PAGE) {
            return Err("the window's memory is not whole pages");
        }
        if length <= 2 * HIGH_GUARD {
            return Err("the window's memory is too small");
        }
        if length > WINDOW_ASK {
            return Err("the window's memory is too large");
        }
        if start < regs::REGION_BELOW {
            return Err("the window's memory is not high");
        }
        let end = start.checked_add(length);
        if end.is_none_or(|end| end > 1 << regs::MEMORY_BITS) {
            return Err("the window's memory lies too high for an entry");
        }
        Ok(())
    }

    /// Set it up: the guards. The weights' memory holds whatever was there. On
    /// an error nothing was written.
    ///
    /// # Safety
    /// As for [`Region::new`].
    pub unsafe fn new(start: u64, length: u64) -> Result<Self, &'static str> {
        Self::check(start, length)?;
        let window = Self {
            start,
            length,
            weights: Some(Piece {
                address: start + HIGH_GUARD,
                length: length - 2 * HIGH_GUARD,
                read_only: true,
            }),
        };
        for guard in window.guards() {
            for address in (guard.start..guard.start + guard.length).step_by(8) {
                // SAFETY: inside the memory the caller gives us, aligned.
                unsafe { (address as *mut u64).write_volatile(pattern(address)) };
            }
        }
        Ok(window)
    }

    pub fn guards(&self) -> [Ours; 2] {
        [self.start, self.start + self.length - HIGH_GUARD].map(|start| Ours {
            start,
            length: HIGH_GUARD,
        })
    }

    /// First byte, and first byte after it, guards included.
    pub const fn span(&self) -> (u64, u64) {
        (self.start, self.start + self.length)
    }

    /// The first changed byte in a guard, as [`Region::first_change`].
    pub fn first_change(&self) -> Option<u64> {
        self.guards().iter().find_map(changed)
    }

    /// Bytes for weights.
    pub(super) const fn weights_length(&self) -> u64 {
        self.length - 2 * HIGH_GUARD
    }

    /// The memory for the weights, for the first caller.
    pub(super) const fn take_weights(&mut self) -> Option<Piece> {
        self.weights.take()
    }
}

/// The first byte of a guard that is not as [`pattern`] says.
fn changed(guard: &Ours) -> Option<u64> {
    (guard.start..guard.start + guard.length)
        .step_by(8)
        .find_map(|address| {
            // SAFETY: a guard, which was written when this was set up.
            // Volatile, because the GPU may write it.
            let now = unsafe { (address as *const u64).read_volatile() };
            let changed = (now ^ pattern(address)).to_le();
            (changed != 0).then(|| address + u64::from(changed.trailing_zeros() / 8))
        })
}

/// Fails to compile if one of these could be copied or has something to do
/// when it is dropped.
const _: () = {
    trait Single<Guess> {
        const YES: () = ();
    }
    impl<T> Single<()> for T {}
    impl<T: Clone> Single<u8> for T {}
    let () = <Region as Single<_>>::YES;
    let () = <Piece as Single<_>>::YES;
    let () = <OneStart as Single<_>>::YES;
    let () = <OnePmuStart as Single<_>>::YES;
    let () = <OneChannel as Single<_>>::YES;
    let () = <High as Single<_>>::YES;
    let () = <Window as Single<_>>::YES;
    assert!(!core::mem::needs_drop::<Region>() && !core::mem::needs_drop::<Piece>());
};

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use alloc::{vec, vec::Vec};

    const FREE: u64 = 0x8000_0000;

    /// Memory that changes while somebody has a view of it.
    pub struct Longs<const N: usize>([core::sync::atomic::AtomicU64; N]);

    impl<const N: usize> From<[u64; N]> for Longs<N> {
        fn from(longs: [u64; N]) -> Self {
            Self(longs.map(|long| long.to_le().into()))
        }
    }

    impl<const N: usize> Longs<N> {
        pub fn view(&self) -> View<'_> {
            View {
                start: self.0.as_ptr().cast(),
                length: N * 8,
                memory: PhantomData,
            }
        }
        pub fn address(&self, at: usize) -> usize {
            self.0.as_ptr() as usize + at
        }
    }

    mod meanwhile {
        extern crate std;
        use core::cell::Cell;
        std::thread_local! {
            /// Where to write eight bytes, once this thread has read there.
            pub static WRITE: Cell<Option<(usize, u64)>> = const { Cell::new(None) };
        }
    }

    /// Right after the next read of one of the eight bytes at `address`, by this
    /// thread and through a [`View`], these are there. Once. The memory must live
    /// until then.
    pub fn written_after_a_read(address: usize, long: u64) {
        assert!(address.is_multiple_of(8));
        meanwhile::WRITE.set(Some((address, long)));
    }

    pub(super) fn write_after_a_read(place: usize) {
        if let Some((address, long)) = meanwhile::WRITE.get() {
            if place / 8 * 8 == address {
                meanwhile::WRITE.set(None);
                // SAFETY: aligned, and memory of the test that asked for this.
                unsafe { (address as *mut u64).write_volatile(long.to_le()) };
            }
        }
    }

    /// Any memory, for what somebody claims.
    pub const fn memory_at(start: u64, length: u64) -> Ours {
        Ours { start, length }
    }

    /// The same memory once more, which no driver can have.
    pub const fn twin(piece: &Piece) -> Piece {
        Piece { ..*piece }
    }

    /// A region in this process's memory, which lies above the limit. The
    /// memory lives as long as the second value.
    pub fn here(shift: u64) -> (Region, Vec<u64>) {
        let mut memory = vec![u64::MAX; (ASK + ALIGN) as usize / 8];
        let start = (memory.as_mut_ptr() as u64).next_multiple_of(PAGE);
        let layout = Layout::new(start + shift, ASK, u64::MAX).unwrap();
        // SAFETY: inside `memory`, which nothing else uses.
        (unsafe { Region::prepare(layout) }, memory)
    }

    #[test]
    fn high_memory_must_be_high_and_not_too_high() {
        const TOP: u64 = 1 << 37;
        for (start, length, good) in [
            (0x2_8000_0000, HIGH_ASK, true),
            (0x4_3400_0000, HIGH_ASK, true),
            (TOP - HIGH_ASK, HIGH_ASK, true),
            (0x2_7fff_f000, HIGH_ASK, false),
            (0x8000_0000, HIGH_ASK, false),
            (0x4_3400_0800, HIGH_ASK, false),
            (0x4_3400_0000, HIGH_ASK - PAGE, false),
            (0x4_3400_0000, HIGH_ASK + 8, false),
            (TOP - HIGH_ASK + PAGE, HIGH_ASK, false),
            (TOP, HIGH_ASK, false),
            (u64::MAX - PAGE + 1, HIGH_ASK, false),
        ] {
            assert_eq!(High::check(start, length).is_ok(), good, "{start:#x}");
        }
        assert_eq!(HIGH_ASK, 320 << 10);
    }

    #[cfg(unix)]
    #[test]
    fn high_memory_has_guards_and_one_source() {
        let mut high = high();
        let (start, end) = high.span();
        assert_eq!(end - start, 320 << 10);
        assert_eq!(high.first_change(), None);
        let source = high.take_source().unwrap();
        assert_eq!(source.address(), start + (64 << 10));
        assert_eq!(source.length(), 192 << 10);
        assert!(source.is_read_only());
        assert!(high.take_source().is_none());
        for at in [start, start + (64 << 10) - 1, start + (256 << 10), end - 1] {
            // SAFETY: a guard of this test's own memory.
            unsafe { *(at as *mut u8) ^= 0x10 };
            assert_eq!(high.first_change(), Some(at));
            // SAFETY: the same.
            unsafe { *(at as *mut u8) ^= 0x10 };
        }
    }

    /// Lend a new region, on memory of [`Low`] that is used again later. `work`
    /// must not keep the region. There is room for only so many below the
    /// limit, so on a machine with many cores some tests wait here.
    #[cfg(unix)]
    pub fn lend<T>(work: impl FnOnce(Region) -> T) -> T {
        extern crate std;
        use std::sync::{Condvar, Mutex};
        const MOST: usize = 16;
        /// Those that are free, and how many are lent.
        static LOWS: Mutex<(Vec<Low>, usize)> = Mutex::new((Vec::new(), 0));
        static BACK: Condvar = Condvar::new();
        /// Comes back also when the test fails, or others would wait for ever.
        struct Lent(Option<Low>);
        impl Drop for Lent {
            fn drop(&mut self) {
                let mut lows = LOWS.lock().unwrap();
                lows.0.extend(self.0.take());
                lows.1 -= 1;
                BACK.notify_one();
            }
        }
        let free = {
            let lows = LOWS.lock().unwrap();
            let mut lows = BACK.wait_while(lows, |lows| lows.1 >= MOST).unwrap();
            lows.1 += 1;
            lows.0.pop()
        };
        let low = Lent(Some(free.unwrap_or_else(Low::new)));
        // SAFETY: whoever had this memory before has dropped its region.
        work(unsafe { low.0.as_ref().unwrap().region() })
    }

    /// New memory of this process, at this address if that is free. Never given
    /// back.
    #[cfg(unix)]
    fn map(wish: u64, length: u64) -> u64 {
        extern crate std;
        use core::ffi::{c_int, c_long, c_void};
        extern "C" {
            // From the C library that `std` is linked with.
            fn mmap(
                at: *mut c_void,
                length: usize,
                protection: c_int,
                flags: c_int,
                file: c_int,
                offset: c_long,
            ) -> *mut c_void;
        }
        /// Private memory without a file.
        const FLAGS: c_int = if cfg!(target_os = "linux") {
            0x22
        } else {
            0x1002
        };
        // SAFETY: asks for new memory. The address is only a wish.
        let got = unsafe { mmap(wish as *mut c_void, length as usize, 3, FLAGS, -1, 0) };
        got as u64
    }

    /// Memory above the limit, near where UEFI has put the model files.
    #[cfg(unix)]
    pub fn high() -> High {
        use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
        static NEXT: AtomicU64 = AtomicU64::new(0x4_3400_0000);
        loop {
            let got = map(NEXT.fetch_add(HIGH_ASK, Relaxed), HIGH_ASK);
            if High::check(got, HIGH_ASK).is_ok() {
                // SAFETY: mapped just now, and nobody else has it.
                return unsafe { High::new(got, HIGH_ASK) }.unwrap();
            }
        }
    }

    /// The same for the window, for so many bytes of weights. Nobody has touched
    /// them, so they need no real memory yet.
    #[cfg(unix)]
    pub fn window(bytes: u64) -> Window {
        use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
        static NEXT: AtomicU64 = AtomicU64::new(0x8_0000_0000);
        let length = bytes + 2 * HIGH_GUARD;
        loop {
            let got = map(NEXT.fetch_add(length, Relaxed), length);
            if Window::check(got, length).is_ok() {
                // SAFETY: mapped just now, and nobody else has it.
                return unsafe { Window::new(got, length) }.unwrap();
            }
        }
    }

    /// Give memory of [`map`] back.
    #[cfg(unix)]
    pub fn unmap(start: u64, length: u64) {
        use core::ffi::{c_int, c_void};
        extern "C" {
            fn munmap(at: *mut c_void, length: usize) -> c_int;
        }
        // SAFETY: the callers have mapped it, and nobody uses it any more.
        assert_eq!(unsafe { munmap(start as *mut c_void, length as usize) }, 0);
    }

    #[test]
    fn the_window_must_be_high_and_fit() {
        const TOP: u64 = 1 << 37;
        const ASK: u64 = WINDOW_ASK;
        // 675 MiB: 45 matrices of 7680 rows, 1024 columns and 2 bytes.
        assert_eq!(ASK, 45 * 7680 * 1024 * 2 + (128 << 10));
        for (start, length, good) in [
            (0x2_8000_0000, ASK, true),
            // Where UEFI has put a model of that size.
            (0x4_338c_2000, ASK, true),
            (TOP - ASK, ASK, true),
            (0x4_338c_2000, (128 << 10) + PAGE, true),
            (0x4_338c_2000, 128 << 10, false),
            (0x4_338c_2000, 0, false),
            (0x4_338c_2000, ASK + PAGE, false),
            (0x4_338c_2000, ASK - 8, false),
            (0x4_338c_2800, ASK, false),
            (0x2_7fff_f000, ASK, false),
            (0x8000_0000, ASK, false),
            (TOP - ASK + PAGE, ASK, false),
            (u64::MAX - PAGE + 1, PAGE * 40, false),
        ] {
            let checked = Window::check(start, length);
            assert_eq!(checked.is_ok(), good, "{start:#x} {length:#x}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_window_has_guards_and_its_weights_once() {
        let mut window = window(3 << 20);
        let (start, end) = window.span();
        assert_eq!(end - start, (3 << 20) + (128 << 10));
        assert_eq!(window.first_change(), None);
        let weights = window.take_weights().unwrap();
        assert_eq!(weights.address(), start + (64 << 10));
        assert_eq!(weights.length(), 3 << 20);
        assert!(weights.is_read_only() && window.take_weights().is_none());
        for at in [start, start + (64 << 10) - 1, end - (64 << 10), end - 1] {
            // SAFETY: a guard of this test's own memory.
            unsafe { *(at as *mut u8) ^= 0x10 };
            assert_eq!(window.first_change(), Some(at));
            // SAFETY: the same.
            unsafe { *(at as *mut u8) ^= 0x10 };
        }
        unmap(start, end - start);
    }

    /// Memory of this process below the limit, where the real region lies, so
    /// that its addresses fit the GPU's registers. Never given back.
    #[cfg(unix)]
    pub struct Low(u64);

    #[cfg(unix)]
    impl Low {
        pub fn new() -> Self {
            use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
            static NEXT: AtomicU64 = AtomicU64::new(0x1_8000_0000);
            loop {
                let wish = NEXT.fetch_add(2 * SIZE, Relaxed);
                assert!(wish + ASK <= regs::REGION_BELOW, "no room below the limit");
                let got = map(wish, ASK);
                if Region::check(got, ASK).is_ok() {
                    return Self(got);
                }
            }
        }

        /// The memory as a new region.
        ///
        /// # Safety
        /// No other region from this memory may be in use.
        pub unsafe fn region(&self) -> Region {
            // SAFETY: mapped above for ever, and as the caller promises.
            unsafe { Region::new(self.0, ASK) }.unwrap()
        }
    }

    /// More at once than there is room for.
    #[test]
    #[cfg(unix)]
    fn many_can_borrow_at_once() {
        extern crate std;
        std::thread::scope(|scope| {
            for _ in 0..40 {
                scope.spawn(|| {
                    lend(|region| {
                        assert_eq!(region.rest_change(), None);
                        std::thread::sleep(core::time::Duration::from_millis(20));
                    });
                });
            }
        });
    }

    /// What the GPU does with a mark while the CPU waits for it: the word goes
    /// from 0 to its number in one write, and the next launch's is 0 again. Read
    /// byte by byte, the board saw 0x5a082400 (2026-12-30).
    #[test]
    #[cfg(unix)]
    #[cfg_attr(miri, ignore = "volatile reads beside atomic writes, as with the GPU")]
    fn a_word_that_is_written_meanwhile_is_never_a_mix() {
        extern crate std;
        use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
        const MARK: u32 = 0x5a08_2431;
        // So many changes seen are enough. With one processor for both there are
        // few, so then a second is.
        const CHANGES: usize = 20_000;
        const LONGEST: core::time::Duration = core::time::Duration::from_secs(1);

        let word = AtomicU32::new(0);
        let is_over = AtomicBool::new(false);
        let view = View {
            start: word.as_ptr().cast_const().cast(),
            length: 4,
            memory: PhantomData,
        };
        let mixed = std::thread::scope(|scope| {
            scope.spawn(|| {
                while !is_over.load(Relaxed) {
                    word.store(MARK.to_le(), Relaxed);
                    word.store(0, Relaxed);
                }
            });
            let (mut before, mut changes, mut mixed) = (Some(0), 0, None);
            let start = std::time::Instant::now();
            let is_enough =
                |changes| changes >= CHANGES || changes > 0 && start.elapsed() >= LONGEST;
            while mixed.is_none() && !is_enough(changes) {
                let now = view.word(0);
                changes += usize::from(now != before);
                before = now;
                mixed = Some(now).filter(|now| ![Some(0), Some(MARK)].contains(now));
            }
            is_over.store(true, Relaxed);
            mixed
        });
        assert_eq!(mixed, None, "a word that was never written");
    }

    /// There is no other way to read one, so none that a wait could take.
    #[test]
    fn a_word_that_is_not_aligned_is_not_read() {
        let words = [0x0403_0201_u32.to_le(), 0x0807_0605_u32.to_le(), 0];
        // SAFETY: the three words, as bytes.
        let bytes = unsafe { core::slice::from_raw_parts(words.as_ptr().cast::<u8>(), 12) };
        let view = View::of(bytes);
        assert_eq!(
            (view.word(0), view.word(4)),
            (Some(0x0403_0201), Some(0x0807_0605))
        );
        for at in [1, 2, 3, 5, 7, 12, usize::MAX - 3, usize::MAX] {
            assert_eq!(view.word(at), None, "{at}");
        }
        // The place in memory decides, not the number.
        let odd = View::of(&bytes[1..]);
        assert_eq!((odd.word(0), odd.word(3)), (None, Some(0x0807_0605)));
    }

    #[test]
    fn the_first_other_byte_is_told_wherever_it_lies() {
        let longs = [0_u64; 3];
        // SAFETY: the three numbers, as bytes.
        let zeros = unsafe { core::slice::from_raw_parts(longs.as_ptr().cast::<u8>(), 24) };
        for start in [0, 3] {
            let view = View::of(&zeros[start..]);
            for at in 0..20 {
                let mut wanted = [0; 20];
                wanted[at..].fill(0x80);
                assert_eq!(view.difference(0, &wanted), Some(at), "from {start}");
            }
        }
    }

    #[test]
    fn a_difference_that_is_gone_at_a_second_look_is_told() {
        let memory = Longs::from([0, 0x80 << 24, 0]);
        written_after_a_read(memory.address(8), 0);
        assert_eq!(memory.view().difference(0, &[0; 24]), Some(11));
        assert_eq!(memory.view().difference(0, &[0; 24]), None);
    }

    #[test]
    fn a_view_ends_with_its_memory() {
        // What lies behind it is there, so that a slip is seen and not a crash.
        let bytes = [0x0707_0707_0707_0707_u64; 2];
        // SAFETY: the two numbers, as bytes.
        let bytes = unsafe { core::slice::from_raw_parts(bytes.as_ptr().cast::<u8>(), 16) };
        let view = View::of(&bytes[..8]);
        assert_eq!((view.byte(7), view.byte(8)), (Some(7), None));
        assert_eq!((view.word(4), view.word(5)), (Some(0x0707_0707), None));
        assert_eq!(view.word(usize::MAX), None);
        assert_eq!(view.difference(0, &bytes[..8]), None);
        assert_eq!(view.difference(0, &bytes[..9]), Some(8));
        assert_eq!(View::of(&[0; 16][..8]).not_zero(0..16), Some(8));
        let longs = [0x0102_0304_0506_0708_u64.to_le(), 9];
        // SAFETY: the first of the two, as bytes.
        let bytes = unsafe { core::slice::from_raw_parts(longs.as_ptr().cast::<u8>(), 8) };
        let view = View::of(bytes);
        assert_eq!(view.long(0), Some(0x0102_0304_0506_0708));
        for at in [1, 4, 8, usize::MAX - 7, usize::MAX] {
            assert_eq!(view.long(at), None);
        }
    }

    #[test]
    fn a_word_is_written_only_inside_the_piece() {
        let (mut region, _memory) = here(0);
        let mut piece = region.take(PAGE, PAGE).unwrap();
        assert_eq!(piece.put(4092, 0x0403_0201), Some(()));
        for at in [1, 4093, 4094, 4096, usize::MAX - 3] {
            assert_eq!(piece.put(at, u32::MAX), None, "{at:#x}");
        }
        assert_eq!(piece.bytes()[4088..], [0, 0, 0, 0, 1, 2, 3, 4]);
        assert_eq!(region.first_change(), None);
        for (at, length, wanted) in [
            (0, 1, Some((0, 64))),
            (63, 2, Some((0, 128))),
            (128, 64, Some((128, 64))),
            (4095, 1, Some((4032, 64))),
            (4095, 2, None),
            (usize::MAX, 2, None),
        ] {
            let part = piece.part(at, length);
            let part = part.map(|ours| (ours.start() - piece.address(), ours.length()));
            assert_eq!(part, wanted, "{at} {length}");
        }
    }

    #[test]
    fn it_fits_wherever_the_pages_begin() {
        for page in 0..1024 {
            let start = FREE + page * PAGE;
            let layout = Layout::new(start, ASK, regs::REGION_BELOW).unwrap();
            assert!(layout.base.is_multiple_of(2 << 20));
            let [(a, b), (c, d)] = layout.guards();
            assert_eq!((a, d), (start, start + ASK));
            assert_eq!((b, c), (layout.base, layout.base + (64 << 20)));
            for guard in [b - a, d - c] {
                assert!((1 << 20..3 << 20).contains(&guard), "{guard:#x}");
            }
        }
    }

    #[test]
    fn it_never_reaches_the_limit() {
        let highest = 0x2_8000_0000 - ASK;
        assert_eq!(Region::check(highest, ASK), Ok(()));
        let high = Err("the memory lies too high for the GPU");
        assert_eq!(Region::check(highest + PAGE, ASK), high);
        assert_eq!(Region::check(highest, ASK + PAGE), high);
        assert_eq!(Region::check(0x4_7000_0000, ASK), high);
        assert_eq!(
            Region::check(FREE, ASK - PAGE),
            Err("the memory is too small")
        );
        for (start, length) in [(0, ASK), (FREE + 8, ASK), (FREE, ASK + 8)] {
            let wrong = Err("the memory is not whole pages");
            assert_eq!(Region::check(start, length), wrong);
        }
        assert!(Region::check(u64::MAX - PAGE + 1, ASK).is_err());
    }

    #[test]
    fn the_region_is_zero_and_every_byte_of_the_guards_is_watched() {
        for shift in [0, 4096, 1 << 20] {
            let (region, _memory) = here(shift);
            // SAFETY: the region is in `_memory`.
            let content =
                unsafe { core::slice::from_raw_parts(region.base() as *const u8, SIZE as usize) };
            assert!(content.iter().all(|byte| *byte == 0));
            assert_eq!(region.first_change(), None);
            let (start, end) = region.span();
            let after = region.base() + SIZE;
            for address in [
                start,
                start + 13,
                region.base() - 1,
                after,
                after + 7,
                end - 1,
            ] {
                let byte = address as *mut u8;
                // SAFETY: as above.
                unsafe {
                    let before = byte.read_volatile();
                    for value in [before ^ 1, before ^ 0x80, !before] {
                        byte.write_volatile(value);
                        assert_eq!(region.first_change(), Some(address));
                    }
                    byte.write_volatile(before);
                }
                assert_eq!(region.first_change(), None);
            }
            // Of two, the first.
            for address in [after, region.base() - 8] {
                let word = address as *mut u64;
                // SAFETY: as above. Every byte becomes another one.
                unsafe { word.write_volatile(!word.read_volatile()) };
            }
            assert_eq!(region.first_change(), Some(region.base() - 8));
        }
    }

    /// A stray write of zeros or ones, or of another place's pattern.
    #[test]
    fn the_pattern_is_unlike_what_strays() {
        for address in (FREE..FREE + (3 << 20)).step_by(8).chain([0x2_7fff_fff8]) {
            let word = pattern(address);
            assert!(word != 0 && word != u64::MAX);
            for other in [
                address + 8,
                address + PAGE,
                address + ALIGN,
                address ^ 1 << 32,
            ] {
                assert_ne!(word, pattern(other));
            }
        }
    }

    #[test]
    fn pieces_never_overlap_and_end_with_the_region() {
        let layout = Layout::new(FREE, ASK, regs::REGION_BELOW).unwrap();
        let mut region = Region {
            layout,
            used: 0,
            start: None,
            pmu_start: None,
            channel: None,
            graphics_channel: None,
        };
        let mut end = region.base();
        for (bytes, align) in [(1, PAGE), (PAGE, PAGE), (5000, 1 << 17), (PAGE, ALIGN)] {
            let piece = region.take(bytes, align).unwrap();
            assert!(piece.address().is_multiple_of(align) && piece.address() >= end);
            assert_eq!(piece.length(), bytes.next_multiple_of(PAGE));
            end = piece.address() + piece.length();
        }
        for (bytes, align) in [
            (0, PAGE),
            (1, 0),
            (1, 1),
            (1, 3 * PAGE),
            (1, 2 * ALIGN),
            (u64::MAX, PAGE),
            (SIZE, PAGE),
        ] {
            assert!(region.take(bytes, align).is_none(), "{bytes:#x} {align:#x}");
        }
        // A refusal takes nothing, and the rest is there to the last page.
        let rest = region.base() + SIZE - end;
        let last = region.take(rest, PAGE).unwrap();
        assert_eq!(last.address(), end);
        assert!(region.take(1, PAGE).is_none());
    }
}
