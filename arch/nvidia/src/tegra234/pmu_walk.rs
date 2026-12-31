// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Reads the finished memory for the PMU's program, as the program will, and
//! says whether every byte of it is right.
//!
//! It gets no value from `pmu_memory.rs`: it states them itself, in decimal, as
//! NVIDIA's driver has them (`sources.md` of OpenSpec `orin-ga10b-compute-v1`).
//! So a slip in the one is not repeated in the other. The page tables are
//! walked by `page_walk.rs`, and may show the program two pieces and nothing
//! else.
//!
//! [`WalkedPmu`] is the only thing that gives out the addresses of this memory,
//! and holds it. From then on only a command can be written there.

use core::fmt;

use super::page_tables::{Rights, Tables};
use super::page_walk::{self, Checked, Run};
use super::pmu_memory::Pieces;
use super::region::{Ours, Piece, View};

/// What is wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrong {
    Tables(page_walk::Wrong),
    /// Something else than the two pieces is there for the program.
    Shown(u64),
    /// Which piece, and the first wrong byte.
    Byte(&'static str, usize),
}

impl fmt::Display for Wrong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tables(wrong) => write!(f, "its page tables: {wrong}"),
            Self::Shown(place) => {
                write!(
                    f,
                    "its page tables show other memory, GPU address {place:#x}"
                )
            }
            Self::Byte(piece, at) => write!(f, "its {piece}, byte {at:#x}"),
        }
    }
}

const NAMES: [&str; 5] = [
    "start values",
    "crash dump",
    "surface",
    "trace",
    "instance block",
];

/// Bytes of a queue element, and of a message.
const COMMAND: usize = 2048;
const MESSAGE: usize = 64;
/// Where the surface has our commands and the program's messages, 16 of each.
const COMMANDS: usize = 33_280;
const MESSAGES: usize = 66_048;

/// Memory for the PMU's program that was looked at and found right.
#[derive(Debug)]
pub struct WalkedPmu {
    pieces: Pieces,
    tables: Checked,
}

/// What is no longer as it was at the start. Only the first is a failure: the
/// others may be the program's own affair.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct After {
    /// The page tables, or the dump that the program writes when it crashes.
    pub broken: Option<Wrong>,
    /// In parts of its memory that we know no use of.
    pub changed: [Option<Wrong>; 4],
}

impl WalkedPmu {
    /// `clean` must clean and invalidate, so that this sees what the program
    /// will.
    pub(super) fn check(
        pieces: Pieces,
        tables: Tables,
        mut clean: impl FnMut(Ours),
    ) -> Result<Self, Wrong> {
        for piece in pieces.each() {
            clean(piece.memory());
        }
        let tables = Checked::new(tables, clean).map_err(Wrong::Tables)?;
        let walked = Self { pieces, tables };
        walked.look_at_tables()?;
        for (number, name) in NAMES.into_iter().enumerate() {
            if let Some(at) = walked.first_wrong(number, false) {
                return Err(Wrong::Byte(name, at));
            }
        }
        Ok(walked)
    }

    /// What the mailboxes get: the address of the first page, in memory and
    /// beside the CPU's caches.
    pub(super) const fn told(&self) -> u64 {
        self.pieces.told.address() + 9_250_393_634_618_998_784
    }

    pub(super) const fn root(&self) -> u64 {
        self.tables.address()
    }

    pub(super) fn each(&self) -> [&Piece; 5] {
        self.pieces.each()
    }

    /// The memory of the page tables.
    pub(super) const fn tables(&self) -> Ours {
        self.tables.memory()
    }

    /// The program sees the surface at 2 MiB, and the trace 64 KiB behind it.
    fn look_at_tables(&self) -> Result<(), Wrong> {
        let run = |place, piece: &Piece| Run {
            place,
            memory: piece.address(),
            length: piece.length(),
            rights: Rights {
                write: true,
                privileged: false,
                cached: false,
            },
        };
        let mut wanted = [
            run(2_097_152, &self.pieces.surface),
            run(3_211_264, &self.pieces.trace),
        ]
        .into_iter();
        let mut other = None;
        let walk = self.tables.list(|run| {
            if wanted.next() != Some(run) {
                other = other.or(Some(run.place));
            }
        });
        walk.map_err(Wrong::Tables)?;
        match other.or(wanted.next().map(|run| run.place)) {
            Some(place) => Err(Wrong::Shown(place)),
            None => Ok(()),
        }
    }

    /// The first byte of a piece that is not as at the start. In the surface,
    /// the parts that `used` names are left out.
    fn first_wrong(&self, piece: usize, used: bool) -> Option<usize> {
        let Some(memory) = self.pieces.each().get(piece).map(|piece| piece.view()) else {
            return Some(0);
        };
        match piece {
            0 => wrong_told(memory, &self.pieces),
            2 => wrong_surface(memory, used),
            4 => wrong_instance(memory, self.root()),
            _ => memory.not_zero(0..memory.length()),
        }
    }

    /// Look at everything again, after the program has run. Clean first.
    pub(super) fn after(&self) -> After {
        let changed = |piece| {
            let at = self.first_wrong(piece, true)?;
            Some(Wrong::Byte(NAMES[piece], at))
        };
        let tables = self.look_at_tables().err();
        After {
            broken: tables.or(changed(1)),
            changed: [changed(0), changed(2), changed(3), changed(4)],
        }
    }

    /// Whether a piece is as before the start. After the pieces come the page
    /// tables.
    #[cfg(test)]
    pub(super) fn is_as_built(&self, piece: usize) -> bool {
        match piece {
            5 => self.look_at_tables().is_ok(),
            _ => self.first_wrong(piece, false).is_none(),
        }
    }

    /// The first bytes of the crash dump, and those of the trace.
    pub(super) fn dump_and_trace(&self) -> [View<'_>; 2] {
        [self.pieces.dump.view(), self.pieces.trace.view()]
    }

    /// Write a command, and zeros behind it. The caller must clean what comes
    /// back, before the program hears of it.
    pub(super) fn put_command(&mut self, slot: u32, words: &[u32]) -> Option<Ours> {
        let start = command(slot)?;
        let surface = &mut self.pieces.surface;
        for number in 0..COMMAND / 4 {
            let word = words.get(number).copied().unwrap_or(0);
            surface.put(start + number * 4, word)?;
        }
        surface.part(start, COMMAND)
    }

    /// A copy of a command's first bytes. Clean before.
    pub(super) fn read_command(&self, slot: u32) -> Option<[u8; 64]> {
        self.copy(command(slot)?)
    }

    /// The memory of a message, and a copy of it. Clean before.
    pub(super) fn message(&self, slot: u32) -> Option<Ours> {
        self.pieces.surface.part(message(slot)?, MESSAGE)
    }
    pub(super) fn read_message(&self, slot: u32) -> Option<[u8; 64]> {
        self.copy(message(slot)?)
    }

    fn copy(&self, start: usize) -> Option<[u8; 64]> {
        let surface = self.pieces.surface.view();
        let mut copy = [0; 64];
        for (at, word) in (start..).step_by(4).zip(copy.chunks_exact_mut(4)) {
            word.copy_from_slice(&surface.word(at)?.to_le_bytes());
        }
        Some(copy)
    }
}

/// Places in the surface. No queue has more than 16 elements.
fn command(slot: u32) -> Option<usize> {
    (slot < 16).then(|| COMMANDS + slot as usize * COMMAND)
}

fn message(slot: u32) -> Option<usize> {
    (slot < 16).then(|| MESSAGES + slot as usize * MESSAGE)
}

/// The first byte that is not as in these words. Everything else is zero.
fn compare(memory: View<'_>, words: &[(usize, u32)]) -> Option<usize> {
    compare_from(0, memory, words, (0, 0))
}

/// The same from a byte on. `free`: the place of one of the words, and its bits
/// that may be anything. Every word is read once.
pub(super) fn compare_from(
    start: usize,
    memory: View<'_>,
    words: &[(usize, u32)],
    free: (usize, u32),
) -> Option<usize> {
    let mut next = start;
    for (at, word) in words {
        let any = if *at == free.0 { free.1 } else { 0 };
        let wrong = memory.not_zero(next..*at).or_else(|| {
            let Some(found) = memory.word(*at) else {
                return memory.difference(*at, &word.to_le_bytes());
            };
            let other = (found ^ word) & !any;
            (other != 0).then(|| at + other.trailing_zeros() as usize / 8)
        });
        if wrong.is_some() {
            return wrong;
        }
        next = at + 4;
    }
    memory.not_zero(next..memory.length())
}

/// Lower and upper half.
pub(super) const fn halves(long: u64) -> [u32; 2] {
    [(long % (1 << 32)) as u32, (long >> 32) as u32]
}

/// What the program is told: 184 bytes, form 1.
fn wrong_told(memory: View<'_>, pieces: &Pieces) -> Option<usize> {
    let [dump_low, dump_high] = halves(pieces.dump.address());
    let block = (pieces.instance.address() / 4096) as u32;
    let words = [
        (0, u32::from_le_bytes(*b"MRVN")),
        (4, 184 + 65_536),
        (8, dump_low),
        (12, dump_high),
        (16, 8192),
        // 204 MHz.
        (120, 204_000_000),
        // Trace: address, size, "through page tables".
        (124, 3_211_264),
        (128, 0),
        (132, 16_384 + 16_777_216),
        // Surface, the same.
        (164, 2_097_152),
        (168, 0),
        (172, 1_048_576 + 16_777_216),
        // Bits 28 and 29: beside the CPU's caches. Bit 30: valid.
        (180, block + (1 << 28) + (1 << 29) + (1 << 30)),
    ];
    compare(memory, &words)
}

/// Its own address, and nothing else.
fn wrong_surface(memory: View<'_>, used: bool) -> Option<usize> {
    let own = [(67_072, 2_097_152), (67_076, 0)];
    if !used {
        return compare(memory, &own);
    }
    // In use: the descriptors, both queues' first elements, all messages, and
    // two words behind our address.
    let first_unused = COMMANDS + 2 * COMMAND;
    memory
        .not_zero(512..COMMANDS)
        .or_else(|| memory.not_zero(first_unused..MESSAGES))
        .or_else(|| memory.not_zero(MESSAGES + 16 * MESSAGE..own[0].0))
        .or_else(|| memory.difference(own[0].0, &2_097_152_u64.to_le_bytes()))
        .or_else(|| memory.not_zero(67_088..memory.length()))
}

/// One address space with these page tables.
fn wrong_instance(memory: View<'_>, root: u64) -> Option<usize> {
    compare(memory, &space_words(root))
}

/// What an instance block says about address spaces: all words that are not
/// zero, the first ones about the only one there is.
pub(super) fn space_words(root: u64) -> [(usize, u32); 6 + 63] {
    let [low, high] = halves(root);
    // System memory beside the CPU's caches, volatile, format 2, big pages of
    // 64 KiB.
    let low = low + 3 + 4 + 1024 + 2048;
    let head = [
        (512, low),
        (516, high),
        (524, 3_405_695_505),
        (664, 1),
        (672, low),
        (676, high),
    ];
    // In each of the other 63 places, 16 bytes apart: none.
    let mut words = [(0, 1); 6 + 63];
    words[..6].copy_from_slice(&head);
    for (number, (at, _)) in words.iter_mut().skip(6).enumerate() {
        *at = 688 + 16 * number;
    }
    words
}
