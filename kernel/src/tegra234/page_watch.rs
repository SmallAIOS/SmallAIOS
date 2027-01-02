// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Notice who still writes to memory after UEFI (OpenSpec
//! `orin-ethernet-rtl8168-v1`, design D2).
//!
//! A device that UEFI's drivers started and nobody stopped goes on writing
//! into UEFI's old buffers. This keeps one sum for each page of memory that
//! UEFI did not leave free, and finds the pages that differ later. It says
//! where, not what: such a page may hold a packet from the network.
//!
//! The pages themselves are read by the caller, so all of this is tested on
//! a PC.

pub const PAGE_BYTES: u64 = 4096;
pub const PAGE_WORDS: usize = PAGE_BYTES as usize / 8;

/// Whether memory of this UEFI type (UEFI 2.10 §7.2) is watched. What a
/// device may have been given is among these: EDK2 allocates shared memory for
/// PCI devices only as types 4 and 6 (`PciRootBridgeIo.c`).
///
/// Left out: 0 and from 11 on, which need not be memory at all; 1, which the
/// running kernel is in; 7, free memory, which the heap is in.
pub const fn is_watched(kind: u32) -> bool {
    matches!(kind, 2..=6 | 9 | 10)
}

/// Sum of a page that is not watched.
const LEFT_OUT: u64 = 0;

/// A sum over a page, never [`LEFT_OUT`]. Good against accidents, not against
/// someone who wants to hide.
pub fn sum(words: impl Iterator<Item = u64>) -> u64 {
    // Every step can be undone, so a single changed word changes the end.
    let mixed = words.fold(0x9E37_79B9_7F4A_7C15u64, |sum, word| {
        (sum ^ word)
            .wrapping_mul(0xD6E8_FEB8_6659_FD93)
            .rotate_left(29)
    });
    if mixed == LEFT_OUT {
        1
    } else {
        mixed
    }
}

/// One piece of memory: type, first address, number of pages.
pub type Piece = (u32, u64, u64);

/// A sum for each watched page, in the order of the memory map.
pub struct Watch<'a> {
    sums: &'a mut [u64],
}

/// How many pages a pass met.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Count {
    pub watched: u64,
    /// Not readable as ordinary memory.
    pub unreadable: u64,
    /// No room for their sums.
    pub too_many: u64,
}

/// Each watched page with its number, type and address.
fn pages(map: impl Iterator<Item = Piece>) -> impl Iterator<Item = (usize, u32, u64)> {
    map.filter(|(kind, ..)| is_watched(*kind))
        .flat_map(|(kind, start, count)| {
            (0..count).map(move |i| (kind, start.wrapping_add(i * PAGE_BYTES)))
        })
        .enumerate()
        .map(|(number, (kind, address))| (number, kind, address))
}

impl<'a> Watch<'a> {
    pub fn new(sums: &'a mut [u64]) -> Self {
        Self { sums }
    }

    /// Take the sum of every page. `read` gives it, or `None` if the page
    /// cannot be read.
    pub fn start(
        &mut self,
        map: impl Iterator<Item = Piece>,
        mut read: impl FnMut(u64) -> Option<u64>,
    ) -> Count {
        let mut count = Count::default();
        for (number, _, address) in pages(map) {
            let Some(slot) = self.sums.get_mut(number) else {
                count.too_many += 1;
                continue;
            };
            *slot = read(address).unwrap_or(LEFT_OUT);
            if *slot == LEFT_OUT {
                count.unreadable += 1;
            } else {
                count.watched += 1;
            }
        }
        count
    }

    /// Stop watching the pages that the kernel itself writes to. Returns how
    /// many of the watched ones those were.
    pub fn leave_out(
        &mut self,
        map: impl Iterator<Item = Piece>,
        mut is_ours: impl FnMut(u64) -> bool,
    ) -> u64 {
        let mut left_out = 0;
        for (number, _, address) in pages(map) {
            if let Some(slot) = self.sums.get_mut(number) {
                if *slot != LEFT_OUT && is_ours(address) {
                    *slot = LEFT_OUT;
                    left_out += 1;
                }
            }
        }
        left_out
    }

    /// Compare, tell `changed` the type and address of every page that
    /// differs, and remember the new sum, so that the next look finds only
    /// what changed since.
    pub fn look(
        &mut self,
        map: impl Iterator<Item = Piece>,
        mut read: impl FnMut(u64) -> Option<u64>,
        mut changed: impl FnMut(u32, u64),
    ) {
        for (number, kind, address) in pages(map) {
            let Some(slot) = self.sums.get_mut(number) else {
                return;
            };
            if *slot == LEFT_OUT {
                continue;
            }
            // A page that cannot be read any more has changed, too.
            let now = read(address).unwrap_or(LEFT_OUT);
            if now != *slot {
                *slot = now;
                changed(kind, address);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    const MAP: [Piece; 6] = [
        (7, 0x10_0000, 4),
        (4, 0x20_0000, 3),
        (1, 0x30_0000, 2),
        (6, 0x40_0000, 2),
        (11, 0x50_0000, 9),
        (2, 0x60_0000, 1),
    ];
    const WATCHED: [u64; 6] = [
        0x20_0000, 0x20_1000, 0x20_2000, 0x40_0000, 0x40_1000, 0x60_0000,
    ];

    fn map() -> impl Iterator<Item = Piece> {
        MAP.into_iter()
    }

    /// A page whose content is its address, unless in `changed`.
    fn page(address: u64, changed: &[u64]) -> Option<u64> {
        Some(sum([address, changed.contains(&address) as u64].into_iter()))
    }

    fn found(watch: &mut Watch, changed: &[u64]) -> Vec<(u32, u64)> {
        let mut all = Vec::new();
        watch.look(map(), |a| page(a, changed), |k, a| all.push((k, a)));
        all
    }

    #[test]
    fn only_memory_that_is_neither_free_nor_ours_is_watched() {
        let watched: Vec<u32> = (0..=20).filter(|k| is_watched(*k)).collect();
        assert_eq!(watched, [2, 3, 4, 5, 6, 9, 10]);
        // Reserved, kernel, free, registers.
        for kind in [0, 1, 7, 11, 12, 0x8000_0000] {
            assert!(!is_watched(kind));
        }
    }

    #[test]
    fn a_sum_notices_any_single_bit_and_the_order() {
        let good = [0u64; PAGE_WORDS];
        let wanted = sum(good.into_iter());
        for word in [0, 1, 255, PAGE_WORDS - 1] {
            for bit in 0..64 {
                let mut bad = good;
                bad[word] ^= 1 << bit;
                assert_ne!(sum(bad.into_iter()), wanted, "word {word} bit {bit}");
            }
        }
        assert_ne!(sum([1, 2].into_iter()), sum([2, 1].into_iter()));
        assert_ne!(sum(core::iter::empty()), LEFT_OUT);
    }

    #[test]
    fn an_untouched_map_stays_quiet_and_a_change_is_told_once() {
        let mut sums = [0; 16];
        let mut watch = Watch::new(&mut sums);
        let count = watch.start(map(), |a| page(a, &[]));
        assert_eq!(
            count,
            Count {
                watched: 6,
                ..Count::default()
            }
        );
        assert_eq!(found(&mut watch, &[]), []);
        // Free memory and the kernel are not looked at.
        assert_eq!(found(&mut watch, &[0x10_0000, 0x30_1000]), []);
        assert_eq!(found(&mut watch, &[0x40_1000]), [(6, 0x40_1000)]);
        assert_eq!(found(&mut watch, &[0x40_1000]), []);
        // Changed back is a change.
        assert_eq!(
            found(&mut watch, &[0x20_0000]),
            [(4, 0x20_0000), (6, 0x40_1000)]
        );
    }

    #[test]
    fn every_watched_page_is_found() {
        for address in WATCHED {
            let mut sums = [0; 6];
            let mut watch = Watch::new(&mut sums);
            watch.start(map(), |a| page(a, &[]));
            let all = found(&mut watch, &[address]);
            assert_eq!(all.len(), 1);
            assert_eq!(all[0].1, address);
        }
    }

    #[test]
    fn pages_of_the_kernel_are_left_out_for_good() {
        let mut sums = [0; 6];
        let mut watch = Watch::new(&mut sums);
        watch.start(map(), |a| page(a, &[]));
        let ours = |a| a == 0x20_1000 || a == 0x10_0000;
        assert_eq!(watch.leave_out(map(), ours), 1);
        assert_eq!(watch.leave_out(map(), ours), 0);
        assert_eq!(found(&mut watch, &[0x20_1000, 0x20_2000]), [(4, 0x20_2000)]);
    }

    #[test]
    fn too_little_room_and_unreadable_pages_are_counted() {
        let mut sums = [0; 4];
        let mut watch = Watch::new(&mut sums);
        let count = watch.start(map(), |a| page(a, &[]).filter(|_| a != 0x20_1000));
        assert_eq!(
            count,
            Count {
                watched: 3,
                unreadable: 1,
                too_many: 2
            }
        );
        // Neither is ever reported.
        assert_eq!(found(&mut watch, &WATCHED).len(), 3);
    }

    #[test]
    fn a_page_that_can_no_longer_be_read_is_told() {
        let mut sums = [0; 6];
        let mut watch = Watch::new(&mut sums);
        watch.start(map(), |a| page(a, &[]));
        let mut all = Vec::new();
        watch.look(
            map(),
            |a| page(a, &[]).filter(|_| a != 0x60_0000),
            |_, a| all.push(a),
        );
        assert_eq!(all, [0x60_0000]);
    }
}
