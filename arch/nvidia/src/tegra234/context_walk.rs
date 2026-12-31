// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Reads the finished memory of step 7 as FECS, the host and the engine will:
//! from the instance blocks through the page tables to headers, images, patches
//! and buffers, and from the runlist to the ring and its commands.
//!
//! It gets no number from `context.rs`, `buffers.rs`, `launch_commands.rs` or
//! `regs.rs`: it states them itself, in decimal, as NVIDIA's headers have them
//! (`sources.md` of OpenSpec `orin-ga10b-compute-v1`). So a slip in the one is
//! not repeated in the other. What is not as it must be is zero, or the memory
//! is refused.
//!
//! What may be done comes from the types, one after the other:
//!
//! 1. [`CheckedContext`]: FECS may bind and save the first context, and the 34
//!    registers may be written.
//! 2. [`SavedImage`]: FECS has saved it, by its own five marks.
//! 3. [`CheckedChannel`]: the channel has its copy, and may be submitted.

use alloc::boxed::Box;
use core::fmt;
use core::ops::Range;

use super::buffers::Pairs;
use super::channel_run::ChannelMemory;
use super::context::{self, Built, Pieces, NAMES};
use super::floorsweep::Parts;
use super::launch_walk::Around;
use super::page_tables::{Rights, MOST};
use super::page_walk::{self, Checked, Run};
use super::pmu_walk::{compare_from, halves, space_words};
use super::region::{Ours, Piece, View};

/// What is wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrong {
    Tables(page_walk::Wrong),
    /// A set of page tables shows other memory than it should, or with other
    /// rights: the GPU's address.
    Shown(u64),
    /// Two things have the same page tables, or some that were used before.
    SameTables,
    /// A piece does not lie where it may.
    Place(&'static str, u64),
    /// Which piece, and its first wrong byte.
    Byte(&'static str, usize),
    /// What an address in memory is for. It leads somewhere else.
    Lead(&'static str, u64),
    /// Which of the 34 writes, and what is wrong with it.
    Pair(usize, &'static str),
    /// What is wrong with a command, and the byte in the commands.
    Command(&'static str, usize),
    /// The byte of a mark that FECS leaves in an image, which is not there.
    NotSaved(usize),
    /// The image has marks and nothing behind its head.
    Empty,
}

impl fmt::Display for Wrong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tables(wrong) => write!(f, "the context's page tables: {wrong}"),
            Self::Shown(place) => write!(
                f,
                "the context's page tables show other memory, GPU address {place:#x}"
            ),
            Self::SameTables => write!(f, "the context's page tables are in use already"),
            Self::Place(piece, at) => write!(f, "the context's {piece} may not lie at {at:#x}"),
            Self::Byte(piece, at) => write!(f, "the context's {piece}, byte {at:#x}"),
            Self::Lead(what, place) => {
                write!(f, "the context's {what}: {place:#x} leads somewhere else")
            }
            Self::Pair(number, what) => write!(f, "write {number} of the 34: {what}"),
            Self::Command(what, at) => write!(f, "the first commands, byte {at:#x}: {what}"),
            Self::NotSaved(at) => write!(f, "FECS left no mark at byte {at:#x} of the image"),
            Self::Empty => write!(f, "FECS left marks in the image, and nothing else"),
        }
    }
}

/// Where the GPU sees things.
const RING: u64 = 4_194_304;
const COMMANDS: u64 = 4_259_840;
const MARKS: u64 = 4_325_376;
const HEADER: u64 = 134_217_728;
const PATCHES: u64 = 134_283_264;
const BUNDLES: u64 = 134_348_800;
const POOL: u64 = 134_479_872;
const IMAGE: u64 = 135_266_304;
const ATTRIBUTES: u64 = 136_314_880;
const TARGETS: u64 = 138_412_032;
const ACCESS_MAP: u64 = 139_460_608;
/// Between these steps 8 and 9 may have their memory.
const WORK: Range<u64> = 268_435_456..536_870_912;
/// And between these the window with weights, which the GPU may only read: 45
/// matrices of 7680 rows, 1024 columns and 2 bytes, from 1 GiB on.
const WINDOW: Range<u64> = 1_073_741_824..1_781_530_624;
/// Where the window may lie in memory: above 10 GiB, below 128 GiB.
const HIGH: Range<u64> = 10_737_418_240..137_438_953_472;

/// Bytes of the image's own head.
const HEAD: usize = 768;
/// How many patches there are.
const COUNT: usize = 34;
/// Where in ring, commands and marks the launches of step 8 begin, the bytes of
/// one, and how many there is room for. In the ring that is one round, which
/// ends with the two entries of the channel's own.
const LAUNCHES: [(usize, usize, usize); 3] = [(16, 8, 510), (1024, 128, 248), (128, 64, 248)];

/// Memory of step 8, which the channel's tables show as well.
#[derive(Debug, Clone, Copy)]
pub(super) struct Work {
    pub memory: Ours,
    pub place: u64,
    pub write: bool,
}

/// What the check must know about the world around this memory.
#[derive(Debug, Clone, Copy)]
pub(super) struct Outside<'a> {
    /// The region, without its guards.
    pub inside: (u64, u64),
    /// The roots of page tables that the GPU had before.
    pub before: &'a [u64],
    pub work: &'a [Work],
}

/// What a set of page tables shows, read once.
struct Shown {
    runs: [Option<Run>; MOST],
}

impl Shown {
    fn read(tables: &Checked) -> Result<Self, Wrong> {
        let mut runs = [None; MOST];
        let mut free = runs.iter_mut();
        let mut lost = None;
        let walk = tables.list(|run| match free.next() {
            Some(free) => *free = Some(run),
            None => lost = Some(run.place),
        });
        walk.map_err(Wrong::Tables)?;
        match lost {
            Some(place) => Err(Wrong::Shown(place)),
            None => Ok(Self { runs }),
        }
    }

    /// Whether the GPU sees at this place the whole of a piece, from its first
    /// byte on.
    fn leads(&self, place: u64, memory: Ours) -> bool {
        let mut runs = self.runs.iter().flatten();
        runs.any(|run| {
            place.checked_sub(run.place).is_some_and(|at| {
                at < run.length
                    && run.memory + at == memory.start()
                    && memory.length() <= run.length - at
            })
        })
    }

    /// Each page must be one of these, and all of these must be there.
    fn must_be(&self, wanted: &[(u64, Ours, Rights)]) -> Result<(), Wrong> {
        let mut found = 0;
        for run in self.runs.iter().flatten() {
            let mut at = 0;
            // A run can go over from one piece to the next.
            while at < run.length {
                let place = run.place + at;
                let of = wanted
                    .iter()
                    .find(|(start, memory, _)| (*start..start + memory.length()).contains(&place));
                let (start, memory, rights) = of.ok_or(Wrong::Shown(place))?;
                let offset = place - start;
                if run.memory + at != memory.start() + offset || run.rights != *rights {
                    return Err(Wrong::Shown(place));
                }
                at += memory.length() - offset;
                found += (memory.length() - offset).min(run.length - (place - run.place));
            }
        }
        // The walk goes upwards, so no place counts twice.
        let all: u64 = wanted.iter().map(|(_, memory, _)| memory.length()).sum();
        match wanted
            .iter()
            .find(|(start, memory, _)| !self.leads(*start, *memory))
        {
            Some((start, ..)) => Err(Wrong::Shown(*start)),
            None if found != all => Err(Wrong::Shown(0)),
            None => Ok(()),
        }
    }
}

/// When the memory is looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum When {
    /// Before FECS knows any of it.
    Fresh,
    /// The channel has its copy, and nobody has it yet.
    Copied,
    /// The channel was stopped, after so many launches of step 8.
    Ended(usize),
}

#[derive(Debug)]
struct All {
    pieces: Pieces,
    first: Checked,
    channel: Checked,
    pairs: Pairs,
    image_bytes: usize,
    numbers: [u32; 2],
    /// TPCs of each PES.
    tpcs: [u32; 2],
}

/// Memory with which FECS may make the first context.
#[derive(Debug)]
pub struct CheckedContext(Box<All>);

/// What was in the image just before FECS saved it. Only to be told: FECS has
/// known the image since the bind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BeforeSave {
    /// Words of its head that are no longer as we wrote them.
    pub changed: usize,
    /// Marks that are there already, so that they prove less afterwards.
    pub marks: usize,
}

/// An image that FECS has saved. Nobody writes to it from here on.
#[derive(Debug)]
pub struct SavedImage {
    all: Box<All>,
    sum: u64,
    /// The first byte behind the size that FECS told, that is not 0. Only to
    /// be told.
    pub beyond: Option<usize>,
}

/// Memory with which the channel may be submitted.
#[derive(Debug)]
pub struct CheckedChannel {
    all: Box<All>,
    sum: u64,
}

fn zero(piece: &Piece, name: &'static str, range: Range<usize>) -> Result<(), Wrong> {
    match piece.view().not_zero(range) {
        Some(at) => Err(Wrong::Byte(name, at)),
        None => Ok(()),
    }
}

fn all_zero(piece: &Piece, name: &'static str) -> Result<(), Wrong> {
    zero(piece, name, 0..piece.length() as usize)
}

/// The piece must have these words, and 0 everywhere else from `start` on.
fn words(
    piece: &Piece,
    name: &'static str,
    start: usize,
    words: impl Iterator<Item = (usize, u32)>,
) -> Result<(), Wrong> {
    words_but(piece, name, start, words, 0)
}

/// The same, but these bits of word 132 may be anything.
fn words_but(
    piece: &Piece,
    name: &'static str,
    start: usize,
    words: impl Iterator<Item = (usize, u32)>,
    free: u32,
) -> Result<(), Wrong> {
    // The longest are the 81 words of an instance block.
    let mut all = [(0, 0); 96];
    let mut count = 0;
    for ((at, word), free) in words.filter(|(at, _)| *at >= start).zip(&mut all) {
        *free = (at, word);
        count += 1;
    }
    match compare_from(start, piece.view(), &all[..count], (528, free)) {
        Some(at) => Err(Wrong::Byte(name, at)),
        None => Ok(()),
    }
}

impl All {
    fn look(
        &self,
        when: When,
        outside: Outside<'_>,
        mut clean: impl FnMut(Ours),
    ) -> Result<(), Wrong> {
        for piece in self.pieces.each() {
            clean(piece.memory());
        }
        for tables in [&self.first, &self.channel] {
            clean(tables.memory());
        }
        self.look_at_places(outside)?;
        let sets = [Shown::read(&self.first)?, Shown::read(&self.channel)?];
        self.look_at_tables(&sets, outside.work)?;
        self.look_at_blocks(when)?;
        self.look_at_headers(when, &sets)?;
        self.look_at_patches(&sets)?;
        self.look_at_commands(when)?;

        let pieces = &self.pieces;
        all_zero(&pieces.access_map, NAMES[17])?;
        if when == When::Fresh {
            let [first, second] = &pieces.images;
            words(first, NAMES[11], 0, [(16, 34)].into_iter())?;
            all_zero(second, NAMES[12])?;
            all_zero(&pieces.bundles, NAMES[13])?;
            all_zero(&pieces.pool, NAMES[14])?;
            all_zero(&pieces.attributes, NAMES[15])?;
            all_zero(&pieces.targets, NAMES[16])?;
        }
        Ok(())
    }

    /// Whole pages in the region, and no byte of it for two things.
    fn look_at_places(&self, outside: Outside<'_>) -> Result<(), Wrong> {
        let (start, end) = outside.inside;
        let tables = [&self.first, &self.channel].map(Checked::memory);
        let pieces = self.pieces.each().map(Piece::memory);
        let names = NAMES.iter().chain(["page tables"; 2].iter());
        let all = || pieces.iter().chain(&tables);
        for (number, (one, name)) in all().zip(names).enumerate() {
            let last = one.start() + one.length();
            let shared = all()
                .take(number)
                .any(|other| one.start() < other.start() + other.length() && other.start() < last);
            if shared || one.start() < start || last > end || !one.start().is_multiple_of(4096) {
                return Err(Wrong::Place(name, one.start()));
            }
        }
        let [first, channel] = self.roots();
        if first == channel || outside.before.iter().any(|b| [first, channel].contains(b)) {
            return Err(Wrong::SameTables);
        }
        Ok(())
    }

    const fn roots(&self) -> [u64; 2] {
        [self.first.address(), self.channel.address()]
    }

    fn look_at_tables(&self, sets: &[Shown; 2], work: &[Work]) -> Result<(), Wrong> {
        let pieces = &self.pieces;
        let rights = |write, privileged| Rights {
            write,
            privileged,
            cached: false,
        };
        let engine = rights(true, true);
        for (set, shown) in sets.iter().enumerate() {
            let none = (0, pieces.ring.memory(), engine);
            let mut wanted = [none; MOST];
            let mut count = 0;
            let mut want = |entry| {
                let free = wanted.get_mut(count).ok_or(Wrong::Shown(0))?;
                *free = entry;
                count += 1;
                Ok::<_, Wrong>(())
            };
            want((HEADER, pieces.headers[set].memory(), engine))?;
            want((PATCHES, pieces.patches[set].memory(), engine))?;
            want((IMAGE, pieces.images[set].memory(), engine))?;
            want((BUNDLES, pieces.bundles.memory(), engine))?;
            want((POOL, pieces.pool.memory(), engine))?;
            want((ATTRIBUTES, pieces.attributes.memory(), engine))?;
            want((TARGETS, pieces.targets.memory(), engine))?;
            want((ACCESS_MAP, pieces.access_map.memory(), engine))?;
            if set == 1 {
                want((RING, pieces.ring.memory(), rights(false, false)))?;
                want((COMMANDS, pieces.commands.memory(), rights(false, false)))?;
                want((MARKS, pieces.marks.memory(), rights(true, false)))?;
                for work in work {
                    let is_in = |range: &Range<u64>, start: u64| {
                        let end = start.checked_add(work.memory.length());
                        start >= range.start && end.is_some_and(|end| end <= range.end)
                    };
                    let is_window = is_in(&WINDOW, work.place)
                        && is_in(&HIGH, work.memory.start())
                        && !work.write;
                    if !is_in(&WORK, work.place) && !is_window {
                        return Err(Wrong::Shown(work.place));
                    }
                    want((work.place, work.memory, rights(work.write, false)))?;
                }
            }
            shown.must_be(&wanted[..count])?;
        }
        Ok(())
    }

    /// The bits of word 132 of both instance blocks that the chip may have set by
    /// now: bit 3, which says how the engine's state was saved, so it is not ours
    /// once FECS has the block. Before that it must be 0.
    ///
    /// It is left out where the word is compared, and not read before: it could
    /// come between the two reads.
    fn theirs(when: When) -> [u32; 2] {
        [when != When::Fresh, matches!(when, When::Ended(_))].map(|is_theirs| match is_theirs {
            true => 8,
            false => 0,
        })
    }

    /// Both instance blocks, the channel's own page and the runlist: what is
    /// found by its address in memory.
    fn look_at_blocks(&self, when: When) -> Result<(), Wrong> {
        let pieces = &self.pieces;
        let [first, channel] = self.roots();
        let block = |root| {
            // The header at 128 MiB. Bit 2: the GPU's own address.
            let context = [(528, 134_217_728 + 4)];
            let spaces = space_words(root);
            let (head, rest) = (spaces.into_iter().take(3), spaces.into_iter().skip(3));
            (head.chain(context), rest)
        };
        let [free_in_first, free_in_channel] = Self::theirs(when);
        // Before word 128 FECS and the host keep their own.
        let after = |fresh: bool| if fresh { 0 } else { 512 };
        let (head, rest) = block(first);
        let start = after(when == When::Fresh);
        words_but(
            &pieces.block,
            NAMES[0],
            start,
            head.chain(rest),
            free_in_first,
        )?;

        let host = [
            // The class of the channel.
            (16, 51_055),
            // How long to try a semaphore: factor 2, exponent 2, no limit.
            (48, 258),
            // The ring at 4 MiB, 2 to the power of 9 entries.
            (72, 4_194_304),
            (76, 9 * 65_536),
            // An empty command header; the first device; its contexts are valid.
            (132, 536_870_912 + 4_194_304),
            (148, 805_306_368 + 1),
            (172, 65_536 + 131_072),
            // Write our page back. Not 256 more: that would be privileged.
            (244, 4096),
            (248, 2_147_483_648),
            // Channel 1, address space 0.
            (252, 65_536),
        ];
        // The method buffer of step 6, 2 MiB into BAR2.
        let method_buffer = [(544, 2_097_152)];
        let (head, rest) = block(channel);
        let all = host
            .into_iter()
            .chain(head)
            .chain(method_buffer)
            .chain(rest);
        let ended = matches!(when, When::Ended(_));
        words_but(
            &pieces.instance,
            NAMES[1],
            after(!ended),
            all,
            free_in_channel,
        )?;

        // The chip writes to the first 512 bytes of the channel's own page.
        let user = after(!ended)..pieces.user.length() as usize;
        zero(&pieces.user, NAMES[2], user)?;

        let [user_low, user_high] = halves(pieces.user.address());
        let [block_low, block_high] = halves(pieces.instance.address());
        let runlist = [
            // A group with a time slice of 128 times 8 units, then one channel
            // in group 1.
            (0, 1 + 65_536 * 3 + 16_777_216 * 128),
            (4, 1),
            (8, 1),
            (12, 0),
            // Both in memory beside the CPU's caches.
            (16, user_low + 48 + 192),
            (20, user_high),
            // This entry is a channel.
            (24, block_low + 1),
            (28, block_high),
        ];
        words(&pieces.runlist, NAMES[3], 0, runlist.into_iter())
    }

    /// From the instance block to the header, and from there to image, patches
    /// and access map, by the addresses that are in memory.
    fn look_at_headers(&self, when: When, sets: &[Shown; 2]) -> Result<(), Wrong> {
        let pieces = &self.pieces;
        let blocks = [&pieces.block, &pieces.instance];
        let blocks = blocks.into_iter().zip(Self::theirs(when));
        for (set, (shown, (block, free))) in sets.iter().zip(blocks).enumerate() {
            // The high half of the image's address is before its low half.
            let long = |view: View<'_>, low: usize, high: usize| {
                let word = |at| view.word(at).map(u64::from);
                Some(word(low)? + (word(high)? << 32))
            };
            let must_lead = |what, place: Option<u64>, piece: &Piece| match place {
                Some(place) if shown.leads(place, piece.memory()) => Ok(()),
                other => Err(Wrong::Lead(what, other.unwrap_or(0))),
            };
            let header = &pieces.headers[set];
            let place = long(block.view(), 528, 532);
            let place = place.and_then(|place| (place & !u64::from(free)).checked_sub(4));
            must_lead("instance block", place, header)?;
            // FECS uses it once it knows the instance block, and may keep
            // something in there.
            if when != When::Fresh && (set == 0 || when != When::Copied) {
                continue;
            }
            let wanted = [
                // The kind: of one subcontext.
                (12, 33),
                (20, 134_283_264),
                (124, 135_266_304),
                (164, 139_460_608),
            ];
            words(header, NAMES[7 + set], 0, wanted.into_iter())?;
            let view = header.view();
            must_lead("header", long(view, 124, 120), &pieces.images[set])?;
            must_lead("header", long(view, 20, 24), &pieces.patches[set])?;
            must_lead("header", long(view, 164, 168), &pieces.access_map)?;
        }
        Ok(())
    }

    /// Both lists of patches, decoded again, and the same for the registers.
    fn look_at_patches(&self, sets: &[Shown; 2]) -> Result<(), Wrong> {
        let pieces = &self.pieces;
        let table = writes(self.tpcs);
        for (set, (patches, shown)) in pieces.patches.iter().zip(sets).enumerate() {
            let view = patches.view();
            let mut registers = self.pairs.iter();
            for (number, (register, value)) in table.iter().enumerate() {
                let wrong = |what| Err(Wrong::Pair(number + 1, what));
                let (at, found) = (view.word(number * 8), view.word(number * 8 + 4));
                if at != Some(*register) {
                    return wrong("another register");
                }
                let Some(found) = found else {
                    return wrong("no value");
                };
                if registers.next() != Some((*register, found)) {
                    return wrong("not the same for the register as for the image");
                }
                match value {
                    Value::Is(value) if found != *value => return wrong("another number"),
                    Value::Is(_) => {}
                    Value::At(buffer, unit, bits) => {
                        let place = found.checked_sub(*bits).map(|p| u64::from(p) * unit);
                        let buffer = match buffer {
                            Buffer::Bundles => &pieces.bundles,
                            Buffer::Pool => &pieces.pool,
                            Buffer::Attributes => &pieces.attributes,
                            Buffer::Targets => &pieces.targets,
                        };
                        if !place.is_some_and(|place| shown.leads(place, buffer.memory())) {
                            return wrong("an address that does not lead to its buffer");
                        }
                    }
                }
            }
            if registers.next().is_some() {
                return Err(Wrong::Pair(COUNT + 1, "more registers than are known"));
            }
            zero(
                patches,
                NAMES[9 + set],
                COUNT * 8..patches.length() as usize,
            )?;
        }
        Ok(())
    }

    /// From the ring to the commands, and what each of them says.
    fn look_at_commands(&self, when: When) -> Result<(), Wrong> {
        let pieces = &self.pieces;
        let launches = match when {
            When::Ended(launches) => launches,
            _ => 0,
        };
        // The launches of step 8 are the business of `launch_walk.rs`.
        let [ring_rest, commands_rest, marks_rest] =
            LAUNCHES.map(|(first, bytes, most)| (first, first + launches.min(most) * bytes));

        let [first, second] = self.numbers;
        if first == 0 || second == 0 || first == second {
            return Err(Wrong::Command("two marks that cannot be told apart", 0));
        }
        let one: [Command; 5] = [
            // The host's own mark: address, number, and "write it now".
            (92, 4_325_376),
            (96, 0),
            (100, first),
            (104, 0),
            (108, 1),
        ];
        let two: [Command; 12] = [
            // The compute class, C7C0.
            (0, 51_136),
            // The window for shared memory at 4 GiB - 32 MiB, that for local
            // memory at 4 GiB - 16 MiB.
            (672, 0),
            (676, 4_261_412_864),
            (1968, 0),
            (1972, 4_278_190_080),
            // Drop code, data and constants, then wait until idle.
            (540, 1 + 16 + 4096),
            (272, 0),
            // The second mark: number, address, "release, one word, flush".
            (344, second),
            (348, 0),
            (352, 4_325_440),
            (356, 0),
            (360, 8),
        ];
        let lists: [(usize, u32, &[Command]); 2] = [(0, 10, &one), (256, 18, &two)];
        let (ring, commands) = (pieces.ring.view(), pieces.commands.view());
        let mut free = 0;
        for (entry, (start, count, wanted)) in lists.into_iter().enumerate() {
            let at = entry * 8;
            let place = COMMANDS as u32 + start as u32;
            // The ring goes round: launches 511 and 512 get these two entries.
            let is_there = launches <= 510 + entry;
            if is_there && (ring.word(at) != Some(place) || ring.word(at + 4) != Some(count * 1024))
            {
                return Err(Wrong::Byte(NAMES[4], at));
            }
            zero(&pieces.commands, NAMES[5], free..start)?;
            free = start + count as usize * 4;
            read_commands(commands, start..free, wanted)?;
        }
        zero(&pieces.commands, NAMES[5], free..commands_rest.0)?;
        for (piece, name, rest) in [
            (&pieces.ring, NAMES[4], ring_rest.1),
            (&pieces.commands, NAMES[5], commands_rest.1),
            (&pieces.marks, NAMES[6], marks_rest.1),
        ] {
            zero(piece, name, rest..piece.length() as usize)?;
        }
        // Beside the two numbers the marks before those of launches are empty.
        let own = if matches!(when, When::Ended(_)) { 4 } else { 0 };
        zero(&pieces.marks, NAMES[6], own..64)?;
        zero(&pieces.marks, NAMES[6], 64 + own..marks_rest.0)
    }

    /// The five marks in the first image.
    fn is_saved(&self) -> Result<(), Wrong> {
        let image = self.pieces.images[0].view();
        match SAVED_WORDS
            .iter()
            .find(|(at, word)| image.word(*at) != Some(*word))
        {
            Some((at, _)) => Err(Wrong::NotSaved(*at)),
            None => Ok(()),
        }
    }

    /// The copy must be the first image but for what is another one for the
    /// channel.
    fn look_at_copy(&self) -> Result<(), Wrong> {
        let [from, to] = self.pieces.images.each_ref().map(Piece::view);
        let wrong = |at| Err(Wrong::Byte(NAMES[12], at));
        for at in (0..HEAD).step_by(4) {
            let wanted = from.word(at).map(|word| in_the_copy(at, word));
            if wanted.is_none() || to.word(at) != wanted {
                return wrong(at);
            }
        }
        for at in (HEAD..self.image_bytes).step_by(8) {
            let wanted = from.long(at);
            if wanted.is_none() || to.long(at) != wanted {
                return wrong(at);
            }
        }
        zero(
            &self.pieces.images[1],
            NAMES[12],
            self.image_bytes..to.length(),
        )
    }

    /// Changes with each single word of the first image.
    fn sum(&self) -> u64 {
        let image = self.pieces.images[0].view();
        (0..image.length()).step_by(8).fold(1, |sum: u64, at| {
            // Multiplied by an odd number, so no step loses anything.
            (sum.rotate_left(5) ^ image.long(at).unwrap_or(0)).wrapping_mul(1_099_511_628_211)
        })
    }
}

/// A method and its value.
type Command = (u32, u32);

/// The commands in these bytes must be these, one method after the other, all
/// on subchannel 1.
fn read_commands(commands: View<'_>, range: Range<usize>, wanted: &[Command]) -> Result<(), Wrong> {
    let wrong = |what, at| Err(Wrong::Command(what, at));
    let mut wanted = wanted.iter();
    let mut at = range.start;
    while at < range.end {
        let header = commands.word(at).unwrap_or(0);
        // Bits 29 to 31: values for methods in a row. 16 to 28: how many. 13 to
        // 15: subchannel. 0 to 11: method, in words.
        let count = (header >> 16) as usize % 8192;
        if header >> 29 != 1 || header >> 12 & 1 != 0 || count == 0 {
            return wrong("a header of another kind", at);
        }
        if header >> 13 & 7 != 1 {
            return wrong("another subchannel", at);
        }
        if count * 4 > range.end - at - 4 {
            return wrong("a command that is cut off", at);
        }
        let values = (at + 4..).step_by(4).take(count);
        at += 4 + count * 4;
        for (method, place) in (header % 4096 * 4..).step_by(4).zip(values) {
            match (wanted.next(), commands.word(place)) {
                (Some((known, _)), _) if *known != method => {
                    return wrong("a method that does not belong there", place);
                }
                (Some((_, wanted)), Some(value)) if value == *wanted => {}
                _ => return wrong("another value", place),
            }
        }
    }
    match wanted.next() {
        Some(_) => wrong("a method is missing", at),
        None => Ok(()),
    }
}

/// The marks, "magic values" 1 to 5 of NVIDIA's header.
const SAVED_WORDS: [(usize, u32); 5] = [
    (252, 1_611_514_078),
    (256, 3_735_932_433),
    (508, 4_207_849_484),
    (512, 196_080_109),
    (764, 3_395_071_469),
];

/// What a word of the copy's head must be, if it is `word` in the first image.
const fn in_the_copy(at: usize, word: u32) -> u32 {
    match at {
        // Counts of saves: until idle, after a block, for graphics, after an
        // instruction, all; and of loads.
        208 | 212 | 216 | 220 | 244 | 248 => 0,
        // Use the access map, and where it is.
        160 => 2,
        164 => 139_460_608,
        168 => 0,
        // The patches.
        16 => 34,
        20 => 134_283_264,
        24 => 0,
        // No counters in bits 0 to 2, nor an address for them.
        40 => word / 8 * 8,
        44 | 148 => 0,
        // Not bit 3.
        60 => word - word / 8 % 2 * 8,
        _ => word,
    }
}

#[derive(Debug, Clone, Copy)]
enum Buffer {
    Bundles,
    Pool,
    Attributes,
    Targets,
}

/// What must be in a register.
#[derive(Debug, Clone, Copy)]
enum Value {
    Is(u32),
    /// The address of a buffer in units of so many bytes, and further bits.
    At(Buffer, u64, u32),
}

/// The 34 registers in their order, with what must be in them.
const fn writes([first, second]: [u32; 2]) -> [(u32, Value); COUNT] {
    const fn is(value: u32) -> Value {
        Value::Is(value)
    }
    const fn at(buffer: Buffer, unit: u64, bits: u32) -> Value {
        Value::At(buffer, unit, bits)
    }
    let valid = 2_147_483_648;
    // Each TPC has 2048 units of alpha and of beta, first all alpha.
    let (a, b) = (first * 2048, second * 2048);
    [
        // Page pool: where, valid and full; the same for the GPCs.
        (4_227_084, at(Buffer::Pool, 256, 0)),
        (4_227_088, is(valid)),
        (4_296_708, at(Buffer::Pool, 256, 0)),
        (4_296_712, is(0)),
        // Bundles: where, valid and 48 blocks of 256 bytes; the same for the GPCs.
        (4_227_076, at(Buffer::Bundles, 256, 0)),
        (4_227_080, is(valid + 48)),
        (4_296_228, at(Buffer::Bundles, 256, 0)),
        (4_296_232, is(valid + 48)),
        // 1152 tokens, 384 states: 48 blocks of 8 states.
        (4_220_104, is(1152 + 384 * 65_536)),
        // Attributes: setup, PE, MPC, once more MPC, TEX; and TEX their size.
        (4_294_672, at(Buffer::Attributes, 4096, valid)),
        (4_298_824, at(Buffer::Attributes, 4096, 268_435_456)),
        (4_299_820, at(Buffer::Attributes, 4096, 268_435_456)),
        (4_299_820, at(Buffer::Attributes, 4096, 268_435_456)),
        (4_300_288, at(Buffer::Attributes, 4096, 0)),
        (4_300_292, is(valid + 1_048_576 / 128)),
        // Shares of beta and alpha. 65535 batches, 512 units of output.
        (4_216_880, is(2048)),
        (4_216_924, is(2048)),
        (4_220_100, is(65_535 + 512 * 65_536)),
        // The first PES, then the second: size, start and steady size of beta, size
        // and start of alpha, size of beta.
        (5_255_360, is(a)),
        (5_255_412, is(a + b)),
        (5_255_408, is(a)),
        (5_255_396, is(a)),
        (5_255_416, is(0)),
        (4_296_352, is(a)),
        (5_255_872, is(b)),
        (5_255_924, is(a + b + a)),
        (5_255_920, is(b)),
        (5_255_908, is(b)),
        (5_255_928, is(a)),
        (4_296_356, is(b)),
        // Render targets: where, blocks, where for the GPCs, nothing for preemption.
        (4_227_184, at(Buffer::Targets, 256, 0)),
        (4_227_188, is(2048)),
        (4_296_756, at(Buffer::Targets, 256, 0)),
        (4_227_192, is(0)),
    ]
}

impl CheckedContext {
    /// As [`Self::check_long`], for tables that take no time.
    #[cfg(test)]
    pub(super) fn check(
        built: Built,
        parts: &Parts,
        outside: Outside<'_>,
        clean: impl FnMut(Ours),
    ) -> Result<Self, Wrong> {
        Self::check_long(built, parts, outside, clean, || ())
    }

    /// Look at everything before FECS gets any of it. `clean` must clean and
    /// invalidate, so that this sees what the GPU will. `between` is called after
    /// each 2 MiB of what the channel's tables show.
    pub(super) fn check_long(
        built: Built,
        parts: &Parts,
        outside: Outside<'_>,
        mut clean: impl FnMut(Ours),
        between: impl FnMut(),
    ) -> Result<Self, Wrong> {
        let Built {
            pieces,
            first,
            channel,
            pairs,
            image_bytes,
            numbers,
        } = built;
        let all = Box::new(All {
            pieces,
            first: Checked::new(first, &mut clean).map_err(Wrong::Tables)?,
            channel: Checked::new_long(channel, &mut clean, between).map_err(Wrong::Tables)?,
            pairs,
            image_bytes,
            numbers,
            tpcs: parts.tpcs(),
        });
        all.look(When::Fresh, outside, clean)?;
        Ok(Self(all))
    }

    /// Look at everything again, while FECS knows none of it.
    pub(super) fn look(&self, outside: Outside<'_>, clean: impl FnMut(Ours)) -> Result<(), Wrong> {
        self.0.look(When::Fresh, outside, clean)
    }

    /// The first instance block, by its address in memory: for FECS's methods
    /// "bind" and "save".
    pub(super) const fn block(&self) -> u64 {
        self.0.pieces.block.address()
    }
    /// The roots of the two sets, first context and channel.
    pub(super) const fn roots(&self) -> [u64; 2] {
        self.0.roots()
    }
    /// The 34 writes, the same as in the patches.
    pub(super) fn pairs(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.0.pairs.iter()
    }

    /// The last words before FECS saves. Nothing is judged of what is there by
    /// now.
    pub(super) fn prepare_save(
        &mut self,
        mut clean: impl FnMut(Ours),
    ) -> Result<BeforeSave, Wrong> {
        let [image, _] = &mut self.0.pieces.images;
        clean(image.memory());
        let view = image.view();
        let fresh = |at| Some(if at == 16 { 34 } else { 0 });
        let head = (0..HEAD).step_by(4);
        let before = BeforeSave {
            changed: head.filter(|at| view.word(*at) != fresh(*at)).count(),
            marks: SAVED_WORDS
                .iter()
                .filter(|(at, word)| view.word(*at) == Some(*word))
                .count(),
        };
        context::forget_depth(image);
        clean(image.memory());
        // No depth buffer, and no address of one.
        for (at, word) in [(28, 1), (32, 0), (96, 0)] {
            if image.view().word(at) != Some(word) {
                return Err(Wrong::Byte(NAMES[11], at));
            }
        }
        Ok(before)
    }

    /// Whether FECS has saved. After its answer and after the flushes; `clean`
    /// cleans and invalidates, and the CPU has written nothing since.
    pub(super) fn saved(self, mut clean: impl FnMut(Ours)) -> Result<SavedImage, Wrong> {
        let Self(all) = self;
        for piece in [&all.pieces.images[0], &all.pieces.patches[0]] {
            clean(piece.memory());
        }
        all.is_saved()?;
        let image = all.pieces.images[0].view();
        if image.not_zero(HEAD..all.image_bytes).is_none() {
            return Err(Wrong::Empty);
        }
        let sets = [Shown::read(&all.first)?, Shown::read(&all.channel)?];
        all.look_at_patches(&sets)?;
        Ok(SavedImage {
            sum: all.sum(),
            beyond: image.not_zero(all.image_bytes..image.length()),
            all,
        })
    }
}

impl SavedImage {
    /// Give the channel its copy, and look at all that the channel will use.
    pub(super) fn copy(
        self,
        outside: Outside<'_>,
        clean: impl FnMut(Ours),
    ) -> Result<CheckedChannel, Wrong> {
        let Self { mut all, sum, .. } = self;
        let bytes = all.image_bytes;
        let [from, to] = &mut all.pieces.images;
        context::copy_image(from.view(), to, bytes).ok_or(Wrong::Byte(NAMES[12], bytes))?;
        let channel = CheckedChannel { all, sum };
        channel.look_before_submit(outside, clean)?;
        Ok(channel)
    }
}

impl ChannelMemory for CheckedChannel {
    fn runlist(&self) -> u64 {
        self.all.pieces.runlist.address()
    }
    fn shared_line(&self) -> Option<Ours> {
        self.all.pieces.user.part(136, 8)
    }
    fn fill_ring_up_to(&mut self, entries: u32) -> Option<()> {
        self.all.pieces.user.put(140, entries)
    }
    fn read_up_to(&self) -> Option<u32> {
        self.all.pieces.user.view().word(136)
    }
    fn mark_line(&self, which: usize) -> Option<Ours> {
        self.all.pieces.marks.part(which.checked_mul(64)?, 4)
    }
    fn number(&self, which: usize) -> Option<u32> {
        self.all.numbers.get(which).copied()
    }
    fn mark(&self, which: usize) -> Option<u32> {
        self.all.pieces.marks.view().word(which.checked_mul(64)?)
    }
}

impl CheckedChannel {
    fn look(&self, when: When, outside: Outside<'_>, clean: impl FnMut(Ours)) -> Result<(), Wrong> {
        self.all.look(when, outside, clean)?;
        self.all.is_saved()?;
        if self.all.sum() != self.sum {
            return Err(Wrong::Byte(NAMES[11], 0));
        }
        Ok(())
    }

    /// Look at everything that the channel will use, the copy of the image
    /// against the first one included.
    pub(super) fn look_before_submit(
        &self,
        outside: Outside<'_>,
        clean: impl FnMut(Ours),
    ) -> Result<(), Wrong> {
        self.look(When::Copied, outside, clean)?;
        self.all.look_at_copy()
    }

    /// The root of the channel's tables.
    pub(super) const fn root(&self) -> u64 {
        self.all.channel.address()
    }

    /// Whether the chip has set the bit of [`All::theirs`], in both blocks.
    pub(super) fn kinds_set(&self) -> [bool; 2] {
        let blocks = [&self.all.pieces.block, &self.all.pieces.instance];
        blocks.map(|block| block.view().word(528).is_some_and(|word| word & 8 != 0))
    }

    /// In how many words the channel's image is another one than the first by
    /// now. Clean and invalidate before.
    pub(super) fn words_written(&self) -> usize {
        let [from, to] = self.all.pieces.images.each_ref().map(Piece::view);
        let places = (0..self.all.image_bytes).step_by(4);
        places.filter(|at| from.word(*at) != to.word(*at)).count()
    }

    /// What a launch of step 8 needs of the channel.
    pub(super) fn around<'a>(&'a mut self, data: &'a [&'a Piece]) -> Around<'a> {
        let All {
            pieces, channel, ..
        } = &mut *self.all;
        Around {
            tables: channel,
            ring: &mut pieces.ring,
            commands: &mut pieces.commands,
            marks: &mut pieces.marks,
            data,
        }
    }

    /// Look at everything again, after the channel was stopped: what must not
    /// have changed. The image of the channel, its header and the engine's
    /// buffers were theirs to write.
    pub(super) fn look_again(
        &self,
        launches: usize,
        outside: Outside<'_>,
        clean: impl FnMut(Ours),
    ) -> Result<(), Wrong> {
        self.look(When::Ended(launches), outside, clean)
    }
}
