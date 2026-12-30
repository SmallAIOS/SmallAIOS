// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Writes what a launch of one of our kernels needs in memory: its code, its
//! descriptor (which NVIDIA calls QMD, here version 3.0), its constant bank,
//! its commands and its entry in the ring.
//!
//! There are places for 248 launches. The launch after the last place takes the
//! first one again, and the ring wraps in the same way behind its 512 entries.
//! That is safe because a launch is written only when the one before it has
//! ended: see [`super::launch_walk::Idle`]. Everything of a place is written
//! anew, and the old mark is cleared.
//!
//! Code and banks are read-only for the GPU. Descriptors are not: their format
//! has room for the hardware's own state, and it may write that back. So they
//! have pages of their own, with a band before and behind them, and nobody
//! judges the words that we leave at 0.
//!
//! This file only writes. Whether the result is right says `launch_walk.rs`,
//! and only its [`super::launch_walk::CheckedLaunch`] may be started.

use super::channel::{Contents, What};
use super::image::{Image, Kernel, Kind, MOST_KERNELS};
use super::launch_commands;
use super::page_tables::{Rights, Tables};
use super::region::{Ours, Piece, Region, PAGE};
use super::regs::{self, Field};

/// What a kernel gets for one parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Argument {
    /// The GPU's address of memory that the kernel reads, and how many bytes.
    Input {
        place: u64,
        bytes: u64,
    },
    /// The same for memory that it writes, or reads and writes.
    Output {
        place: u64,
        bytes: u64,
    },
    Number(u32),
}

/// One launch, as somebody wants it.
#[derive(Debug, Clone, Copy)]
pub struct Asked<'a> {
    pub program: Program<'a>,
    /// Blocks of threads, and threads of a block, in x, y and z.
    pub blocks: [u32; 3],
    pub threads: [u32; 3],
    pub arguments: &'a [Argument],
    /// What the launch leaves as its mark. Not 0, and best another one each time.
    pub number: u32,
}

/// A kernel whose code is in the GPU's memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Program<'a> {
    kernel: Kernel<'a>,
    at: usize,
}

impl<'a> Program<'a> {
    pub const fn kernel(&self) -> &Kernel<'a> {
        &self.kernel
    }
    /// The first byte of its code in the piece of all code.
    pub(super) const fn at(&self) -> usize {
        self.at
    }
}

/// Bytes that a launch keeps in the copies: descriptor, then bank.
const COPY: usize = regs::DESCRIPTOR_BYTES + regs::BANK_BYTES;

/// The memory of all launches.
#[derive(Debug)]
pub struct Pieces {
    pub(super) code: Piece,
    pub(super) banks: Piece,
    /// With a band page at each end.
    pub(super) descriptors: Piece,
    /// What was written to descriptors and banks, for the CPU alone.
    copies: Piece,
}

impl Pieces {
    /// Of these the GPU never sees the last.
    pub fn take(region: &mut Region) -> Option<Self> {
        let mut take = |bytes| region.take(bytes, PAGE);
        Some(Self {
            code: take(regs::CODE_PAGES * PAGE)?,
            banks: take(regs::BANK_PAGES * PAGE)?,
            descriptors: take(regs::DESCRIPTOR_PAGES * PAGE)?,
            copies: take((regs::MOST_LAUNCHES * COPY) as u64)?,
        })
    }

    /// Show them to the GPU, before the tables are checked.
    pub fn map(&self, tables: &mut Tables) -> Result<(), &'static str> {
        tables.map(&self.code, regs::CODE_PLACE, Rights::READ)?;
        tables.map(&self.banks, regs::BANKS_PLACE, Rights::READ)?;
        let writable = Rights::READ_WRITE;
        tables.map(&self.descriptors, regs::DESCRIPTORS_PLACE, writable)
    }

    /// The same as [`Self::map`], for the check of the channel's tables:
    /// memory, the GPU's address, and whether it may write there.
    pub(super) const fn shown(&self) -> [(Ours, u64, bool); 3] {
        [
            (self.code.memory(), regs::CODE_PLACE, false),
            (self.banks.memory(), regs::BANKS_PLACE, false),
            (self.descriptors.memory(), regs::DESCRIPTORS_PLACE, true),
        ]
    }

    /// Put these kernels of an image into memory, in this order, and fill the
    /// bands. Before the GPU knows any of it.
    pub(super) fn load<'a>(
        mut self,
        image: &Image<'a>,
        names: &[&str],
        contents: Contents,
    ) -> Result<Loaded<'a>, &'static str> {
        let mut programs = [None; MOST_KERNELS];
        if names.len() > programs.len() {
            return Err("more kernels than an image has");
        }
        let mut free = 0;
        for (number, name) in names.iter().enumerate() {
            if names.iter().take(number).any(|other| other == name) {
                return Err("a kernel is wanted twice");
            }
            let kernel = *image.kernel(name).ok_or("the image has no such kernel")?;
            let code = kernel.code();
            let into = self.code.bytes().get_mut(free..);
            let into = into.and_then(|into| into.get_mut(..code.len()));
            let into = into.ok_or("too much code for its memory")?;
            into.copy_from_slice(code);
            // There is room for as many as there are names.
            if let Some(program) = programs.get_mut(number) {
                *program = Some(Program { kernel, at: free });
            }
            free = (free + code.len()).next_multiple_of(regs::PROGRAM_ALIGN);
        }
        for range in super::launch_walk::BANDS {
            let at = range.start;
            let bytes = self.descriptors.bytes()[range].chunks_exact_mut(8);
            for (number, bytes) in bytes.enumerate() {
                let long = contents.long(What::Bands, at + number * 8);
                bytes.copy_from_slice(&long.to_le_bytes());
            }
        }
        Ok(Loaded {
            pieces: self,
            programs,
            contents,
        })
    }

    /// The words of the descriptor and of the bank at a place, as we wrote them
    /// for its last launch. None if there is no such place or word.
    pub(super) fn written(&self, place: usize, at: usize) -> Option<u32> {
        let start = place.checked_mul(COPY)?;
        let word = self.copies.view().word(start.checked_add(at)?);
        word.filter(|_| at < COPY)
    }
}

/// Memory with code in it, which nobody has checked.
#[derive(Debug)]
pub struct Loaded<'a> {
    pub(super) pieces: Pieces,
    pub(super) programs: [Option<Program<'a>>; MOST_KERNELS],
    pub(super) contents: Contents,
}

/// The descriptor's words.
struct Descriptor([u32; regs::DESCRIPTOR_BYTES / 4]);

impl Descriptor {
    /// Set a field, which was 0. An error if the value is too large for it.
    fn set(&mut self, (first, last): Field, value: u64) -> Result<(), &'static str> {
        const LARGE: &str = "a value is too large for the descriptor";
        if value >> (last - first + 1) != 0 {
            return Err(LARGE);
        }
        for bit in 0..=last - first {
            let word = self.0.get_mut((first + bit) as usize / 32).ok_or(LARGE)?;
            *word |= ((value >> bit) as u32 & 1) << ((first + bit) % 32);
        }
        Ok(())
    }
}

fn descriptor(asked: &Asked<'_>, code: u64, bank: u64) -> Result<Descriptor, &'static str> {
    let kernel = asked.program.kernel();
    let mut all = Descriptor([0; regs::DESCRIPTOR_BYTES / 4]);
    let [blocks_x, blocks_y, blocks_z] = asked.blocks.map(u64::from);
    let [threads_x, threads_y, threads_z] = asked.threads.map(u64::from);
    let half = 1 << 32;
    for (field, value) in [
        (regs::FIELD_SM_CACHING, 1),
        (regs::FIELD_DROP_TEXTURE_HEADERS, 1),
        (regs::FIELD_DROP_SAMPLERS, 1),
        (regs::FIELD_DROP_TEXTURES, 1),
        (regs::FIELD_DROP_DATA, 1),
        (regs::FIELD_DROP_CODE, 1),
        (regs::FIELD_DROP_CONSTANTS, 1),
        (regs::FIELD_BARRIER_BEFORE, 1),
        (regs::FIELD_CALL_LIMIT, 1),
        (regs::FIELD_BLOCKS_X, blocks_x),
        (regs::FIELD_BLOCKS_Y, blocks_y),
        (regs::FIELD_BLOCKS_Z, blocks_z),
        (regs::FIELD_VERSION, 3),
        (regs::FIELD_THREADS_X, threads_x),
        (regs::FIELD_THREADS_Y, threads_y),
        (regs::FIELD_THREADS_Z, threads_z),
        (regs::FIELD_BANK_VALID, 1),
        (regs::FIELD_REGISTERS, kernel.registers().into()),
        (regs::FIELD_BARRIERS, kernel.barriers().into()),
        (regs::FIELD_BANK_LOW, bank % half),
        (regs::FIELD_BANK_HIGH, bank / half),
        (regs::FIELD_BANK_DROP, 1),
        (
            regs::FIELD_BANK_SIZE,
            u64::from(kernel.bank_bytes()).div_ceil(16),
        ),
        (regs::FIELD_CODE_LOW, code % half),
        (regs::FIELD_CODE_HIGH, code / half),
    ] {
        all.set(field, value)?;
    }
    Ok(all)
}

/// The constant bank. What the words for stack and base mean is inferred.
fn bank(asked: &Asked<'_>) -> Result<[u32; regs::BANK_BYTES / 4], &'static str> {
    const LONG: &str = "too many arguments for the constant bank";
    let mut words = [0; regs::BANK_BYTES / 4];
    let mut put = |at: usize, word: u32| {
        *words.get_mut(at / 4).ok_or(LONG)? = word;
        Ok::<_, &str>(())
    };
    for (at, threads) in (regs::BANK_THREADS_AT..).step_by(4).zip(asked.threads) {
        put(at, threads)?;
    }
    for (at, blocks) in (regs::BANK_BLOCKS_AT..).step_by(4).zip(asked.blocks) {
        put(at, blocks)?;
    }
    // A stack that nobody uses begins at 0, and all addresses count from 0.
    put(regs::BANK_STACK_AT, 0)?;
    put(regs::BANK_BASE_AT, 0)?;
    put(regs::BANK_BASE_AT + 4, 0)?;
    let mut kinds = asked.program.kernel().parameters();
    let mut at = regs::BANK_PARAMETERS_AT as usize;
    for argument in asked.arguments {
        match (kinds.next(), argument) {
            (
                Some(Kind::Address),
                Argument::Input { place, .. } | Argument::Output { place, .. },
            ) => {
                put(at, *place as u32)?;
                put(at + 4, (place >> 32) as u32)?;
                at += 8;
            }
            (Some(Kind::Number), Argument::Number(number)) => {
                put(at, *number)?;
                at += 4;
            }
            _ => return Err("the arguments are not those of the kernel"),
        }
    }
    match kinds.next() {
        None => Ok(words),
        Some(_) => Err("an argument is missing"),
    }
}

/// The place of a launch, counted from 0: for its descriptor, bank, commands
/// and mark.
pub(super) const fn place_of(launch: usize) -> usize {
    launch % regs::MOST_LAUNCHES
}

/// The entry of a launch in the ring, behind the channel's own first two.
pub(super) const fn entry_of(launch: usize) -> usize {
    (regs::LAUNCH_ENTRY + launch) % (1 << regs::RING_ENTRIES_LOG2)
}

/// Write everything for launch number `launch`, counted from 0, whose place no
/// launch uses any more. If it is refused, nothing was written.
pub(super) fn write(
    pieces: &mut Pieces,
    launch: usize,
    asked: &Asked<'_>,
    [commands, ring, marks]: [&mut Piece; 3],
) -> Result<(), &'static str> {
    let threads = asked
        .threads
        .iter()
        .try_fold(1u32, |a, b| a.checked_mul(*b));
    if asked.blocks.contains(&0) || !threads.is_some_and(|t| t > 0 && t <= regs::MOST_THREADS) {
        return Err("no blocks, no threads, or too many threads in a block");
    }
    if asked.program.kernel().shared() != 0 {
        // Nothing with a source says what the descriptor must hold for one.
        return Err("no kernel with shared memory can be started yet");
    }
    if asked.number == 0 {
        return Err("a mark of 0 cannot be seen");
    }
    let code = regs::CODE_PLACE + asked.program.at() as u64;
    let place = place_of(launch);
    let bank_at = place * regs::BANK_BYTES;
    let descriptor_at = regs::DESCRIPTORS_AT + place * regs::DESCRIPTOR_BYTES;
    let descriptor = descriptor(asked, code, regs::BANKS_PLACE + bank_at as u64)?;
    let bank = bank(asked)?;
    let mark = regs::LAUNCH_MARK_AT + place * regs::LAUNCH_MARK_BYTES;
    let words = launch_commands::words(
        regs::DESCRIPTORS_PLACE + descriptor_at as u64,
        regs::MARKS_PLACE + mark as u64,
        asked.number,
    )
    .ok_or("a descriptor at a place that no command can say")?;
    let commands_at = regs::LAUNCH_COMMANDS_AT + place * regs::LAUNCH_COMMANDS_BYTES;
    let entry = [
        // Far below 4 GiB, so the second word has only the length.
        (regs::COMMANDS_PLACE + commands_at as u64) as u32,
        (words.len() as u32) << regs::RING_WORDS_SHIFT,
    ];
    let entry_at = entry_of(launch) * 8;
    let copy = place * COPY;
    let ends = [
        (&*ring, entry_at + 8),
        (&*commands, commands_at + regs::LAUNCH_COMMANDS_BYTES),
        (&*marks, mark + regs::LAUNCH_MARK_BYTES),
    ];
    if ends.iter().any(|(piece, end)| *end as u64 > piece.length()) {
        return Err("the channel has no place for this launch");
    }
    let Pieces {
        banks,
        descriptors,
        copies,
        ..
    } = pieces;
    let put = |piece: &mut Piece, at: usize, words: &[u32]| {
        for (at, word) in (at..).step_by(4).zip(words) {
            // All of it is inside, as the constants say or as seen above.
            piece.put(at, *word).ok_or("a place outside its memory")?;
        }
        Ok::<_, &str>(())
    };
    if launch != place {
        // The mark that the place's last launch has left. A new place is not
        // cleared, so that a mark in there is found.
        put(marks, mark, &[0; regs::LAUNCH_MARK_BYTES / 4])?;
    }
    put(copies, copy, &descriptor.0)?;
    put(copies, copy + regs::DESCRIPTOR_BYTES, &bank)?;
    put(banks, bank_at, &bank)?;
    put(descriptors, descriptor_at, &descriptor.0)?;
    put(commands, commands_at, &words)?;
    put(ring, entry_at, &entry)
}
