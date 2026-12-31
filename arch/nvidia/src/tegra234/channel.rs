// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Writes all memory of the first channel, for step 6: its instance block, its
//! runlist, its ring with two lists of commands, the source and target of the
//! copy, and page tables for them and for the method buffer behind BAR2.
//!
//! **Four of these the GPU finds by their addresses in memory,** past every
//! page table: both instance blocks, the channel's own page (USERD) and the
//! runlist.
//!
//! This file only writes. Whether the result is right says `channel_walk.rs`,
//! and only its [`super::channel_walk::CheckedChannel`] gives out addresses.

use super::commands::{Form, List};
use super::instance::{fill_instance, put, put_long};
use super::page_tables::{Rights, Tables};
use super::region::{Piece, Region, View, PAGE, SOURCE};
use super::regs;

/// The memory of the channel without its page tables. The method buffer has a
/// page on each side that nobody ever gets.
#[derive(Debug)]
pub(super) struct Pieces {
    pub instance: Piece,
    pub bar2: Piece,
    pub user: Piece,
    pub runlist: Piece,
    pub ring: Piece,
    pub commands: Piece,
    pub marks: Piece,
    pub source: Piece,
    pub target: Piece,
    pub before: Piece,
    pub buffer: Piece,
    pub behind: Piece,
}

pub(super) const NAMES: [&str; 12] = [
    "instance block",
    "instance block of BAR2",
    "own page",
    "runlist",
    "ring",
    "commands",
    "marks",
    "source",
    "target",
    "page before the method buffer",
    "method buffer",
    "page behind the method buffer",
];

impl Pieces {
    fn take(region: &mut Region, source: Option<Piece>) -> Option<Self> {
        let mut take = |bytes| region.take(bytes, PAGE);
        Some(Self {
            instance: take(PAGE)?,
            bar2: take(PAGE)?,
            user: take(PAGE)?,
            runlist: take(PAGE)?,
            ring: take(PAGE)?,
            commands: take(PAGE)?,
            marks: take(PAGE)?,
            source: match source {
                Some(high) => high,
                None => take(SOURCE)?,
            },
            target: take(SOURCE)?,
            before: take(PAGE)?,
            buffer: take(regs::METHOD_BUFFER_PAGES * PAGE)?,
            behind: take(PAGE)?,
        })
    }

    /// In the order of [`NAMES`].
    pub fn each(&self) -> [&Piece; NAMES.len()] {
        [
            &self.instance,
            &self.bar2,
            &self.user,
            &self.runlist,
            &self.ring,
            &self.commands,
            &self.marks,
            &self.source,
            &self.target,
            &self.before,
            &self.buffer,
            &self.behind,
        ]
    }
}

/// What lies in the memory that is not for the GPU to interpret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum What {
    /// The source, and what the CPU writes over it in case 2.
    First,
    Second,
    /// The target before the copy: no byte of it is as in the source.
    Untouched,
    /// Before and behind source, target and method buffer.
    Bands,
}

/// Patterns that are other ones in every boot, so what an earlier boot has left
/// in memory never looks like the result of this one.
#[derive(Debug, Clone, Copy)]
pub(super) struct Contents {
    seed: u64,
}

/// Every step can be undone, so no two inputs have the same result.
pub(super) const fn mix(value: u64) -> u64 {
    // Odd numbers without a pattern.
    let value = value.wrapping_mul(11_400_714_819_323_198_485);
    let value = (value ^ value >> 32).wrapping_mul(13_787_848_793_156_543_929);
    value ^ value >> 29
}

impl Contents {
    /// `seed` is a counter that is another one in every boot.
    pub const fn new(seed: u64) -> Self {
        Self { seed }
    }

    /// The eight bytes at a multiple of 8.
    pub const fn long(self, what: What, at: usize) -> u64 {
        // Far above every place.
        let kind = match what {
            What::First | What::Untouched => 0,
            What::Second => 1 << 40,
            What::Bands => 1 << 41,
        };
        let pattern = mix(self.seed ^ mix(kind | at as u64));
        match what {
            What::Untouched => !pattern,
            _ => pattern,
        }
    }

    /// The numbers of the marks A and B. Neither zero nor like an error answer,
    /// and never the same.
    pub fn numbers(self) -> [u32; 2] {
        let like_an_error = |number: u32| {
            [0, regs::NO_REGISTER, regs::NO_ANSWER, u32::MAX >> 16].contains(&(number >> 16))
        };
        let mut numbers = (0..)
            .map(|index: u32| mix(self.seed ^ mix(1 << 42 | u64::from(index))) as u32)
            .filter(|number| !like_an_error(*number));
        // It has no end.
        let first = numbers.next().unwrap_or(1);
        let second = numbers.find(|number| *number != first);
        [first, second.unwrap_or(2)]
    }

    /// The first byte of a range that is not as it should be. Clean and
    /// invalidate before.
    pub fn difference(
        self,
        view: &View<'_>,
        what: What,
        range: core::ops::Range<usize>,
    ) -> Option<usize> {
        range.step_by(8).find_map(|at| {
            let wanted = self.long(what, at);
            let Some(found) = view.long(at) else {
                return view.difference(at, &wanted.to_le_bytes());
            };
            // Told from what was read: in a second look it could be gone.
            let other = found ^ wanted;
            (other != 0).then(|| at + other.trailing_zeros() as usize / 8)
        })
    }

    fn fill(self, piece: &mut Piece, what: What, range: core::ops::Range<usize>) {
        let start = range.start;
        for (index, bytes) in piece.bytes()[range].chunks_exact_mut(8).enumerate() {
            let long = self.long(what, start + index * 8);
            bytes.copy_from_slice(&long.to_le_bytes());
        }
    }

    /// Data with a band before and behind it.
    fn fill_with_bands(self, piece: &mut Piece, what: What) {
        const DATA: usize = regs::COPY_BYTES;
        self.fill(piece, What::Bands, 0..DATA);
        self.fill(piece, what, DATA..2 * DATA);
        self.fill(piece, What::Bands, 2 * DATA..3 * DATA);
    }
}

/// Memory that was filled, and nobody has checked.
pub(super) struct Built {
    pub pieces: Pieces,
    pub own: Tables,
    pub of_bar2: Tables,
}

/// Take the memory and fill it. `source` is there if it lies above the region.
pub(super) fn build(
    region: &mut Region,
    source: Option<Piece>,
    contents: Contents,
    form: Form,
) -> Result<Built, &'static str> {
    const NONE: &str = "there is no memory left";
    let mut tables = || {
        let memory = region.take(regs::CHANNEL_TABLE_PAGES * PAGE, PAGE);
        let memory = memory.ok_or(NONE)?;
        Ok::<_, &str>((memory.address(), Tables::new(memory)))
    };
    let (root, mut own) = tables()?;
    let (root_of_bar2, mut of_bar2) = tables()?;
    let mut pieces = Pieces::take(region, source).ok_or(NONE)?;

    let (read, write) = (Rights::READ, Rights::READ_WRITE);
    own.map(&pieces.ring, regs::RING_PLACE, read)?;
    own.map(&pieces.commands, regs::COMMANDS_PLACE, read)?;
    own.map(&pieces.marks, regs::MARKS_PLACE, write)?;
    own.map(&pieces.source, regs::SOURCE_PLACE, read)?;
    own.map(&pieces.target, regs::TARGET_PLACE, write)?;
    of_bar2.map(&pieces.buffer, regs::METHOD_BUFFER_PLACE, write)?;

    contents.fill_with_bands(&mut pieces.source, What::First);
    contents.fill_with_bands(&mut pieces.target, What::Untouched);
    for band in [&mut pieces.before, &mut pieces.behind] {
        let all = band.length() as usize;
        contents.fill(band, What::Bands, 0..all);
    }

    fill_instance(&mut pieces.instance, root);
    fill_host_part(&mut pieces.instance);
    // BAR2 has only page tables, and no address spaces.
    let root = root_of_bar2 | u64::from(regs::INSTANCE_ROOT_FORM);
    put_long(&mut pieces.bar2, regs::INSTANCE_ROOT_AT, root);

    fill_runlist(&mut pieces.runlist, &pieces.user, &pieces.instance);

    let [first, second] = contents.numbers();
    let lists = [
        (0, List::Mark(first)),
        (regs::COMMANDS_B_AT, List::Copy(form, second)),
    ];
    for (entry, (at, list)) in lists.into_iter().enumerate() {
        let (words, count) = list.words();
        for (index, word) in words[..count].iter().enumerate() {
            put(&mut pieces.commands, at + index * 4, *word);
        }
        // Far below 4 GiB, so the upper half has only the length.
        let place = regs::COMMANDS_PLACE + at as u64;
        let words = (count as u64) << (32 + regs::RING_WORDS_SHIFT);
        put_long(&mut pieces.ring, entry * 8, place | words);
    }
    Ok(Built {
        pieces,
        own,
        of_bar2,
    })
}

/// The part of the instance block in which the host finds the ring, and keeps
/// the state of the channel while another one runs. The channel is not
/// privileged. In both steps its method buffer is that of step 6.
pub(super) fn fill_host_part(block: &mut Piece) {
    // The upper half of the ring's address is zero.
    let ring = regs::RING_PLACE;
    let size = regs::RING_ENTRIES_LOG2 << regs::HOST_RING_SIZE_SHIFT;
    let words = [
        (regs::HOST_SIGNATURE_AT, regs::HOST_SIGNATURE),
        (regs::HOST_ACQUIRE_AT, regs::HOST_ACQUIRE),
        (regs::HOST_RING_AT, ring as u32),
        (regs::HOST_RING_AT + 4, (ring >> 32) as u32 | size),
        (regs::HOST_HEADER_AT, regs::HOST_HEADER),
        (regs::HOST_DEVICE_AT, regs::HOST_DEVICE),
        (regs::HOST_TARGET_AT, regs::CONTEXTS_VALID),
        (regs::HOST_CONFIG_AT, regs::HOST_CONFIG),
        (regs::HOST_EVENTS_AT, regs::HOST_EVENTS),
        (
            regs::HOST_CHANNEL_AT,
            regs::CHANNEL_NUMBER << regs::HOST_CHANNEL_SHIFT,
        ),
    ];
    for (at, word) in words {
        put(block, at, word);
    }
    put_long(block, regs::METHOD_BUFFER_AT, regs::METHOD_BUFFER_PLACE);
}

/// A group with one channel. Each runlist has a table of channels of its own,
/// so the one of step 7 is number 1 as well.
pub(super) fn fill_runlist(runlist: &mut Piece, user: &Piece, instance: &Piece) {
    let (user, instance) = (user.address(), instance.address());
    let entries = [
        regs::RUNLIST_GROUP,
        1,
        regs::CHANNEL_NUMBER,
        0,
        user as u32 | regs::RUNLIST_USERD_FORM,
        (user >> 32) as u32,
        instance as u32 | regs::RUNLIST_CHANNEL_FORM,
        (instance >> 32) as u32,
    ];
    for (at, word) in (0..).step_by(4).zip(entries) {
        put(runlist, at, word);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tegra234::region::tests::{written_after_a_read, Longs};

    /// What the GPU puts right after the CPU has seen it wrong was wrong.
    #[test]
    fn a_byte_that_is_right_only_at_a_second_look_is_told() {
        let contents = Contents::new(7);
        let right = [0, 8, 16].map(|at| contents.long(What::Second, at));
        for byte in 0..8 {
            let wrong = right[1] ^ 0x80 << (byte * 8);
            let memory = Longs::from([right[0], wrong, right[2]]);
            let look = || contents.difference(&memory.view(), What::Second, 0..24);
            written_after_a_read(memory.address(8), right[1]);
            assert_eq!(look(), Some(8 + byte));
            // It is right by now.
            assert_eq!(look(), None);
        }
        // What lies behind the memory is not right, either.
        let memory = Longs::from(right);
        let all = contents.difference(&memory.view(), What::Second, 0..32);
        assert_eq!(all, Some(24));
    }
}
