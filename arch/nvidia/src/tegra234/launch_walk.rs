// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Reads a finished launch from memory, as the GPU will: from its entry in the
//! ring to the commands, from there to the descriptor, and on to code, constant
//! bank and arguments. Each address is looked up in the page tables, and must
//! lead to the piece that it belongs to, with no more rights than it needs.
//!
//! It gets no number from `launch.rs`, `launch_commands.rs` or `regs.rs`: it
//! states them itself, in decimal, as NVIDIA's class headers have them
//! (`sources.md` of OpenSpec `orin-ga10b-compute-v1`). So a slip in the one is
//! not repeated in the other. **Every bit is judged:** what is not as it must be
//! is zero, or the launch is refused.
//!
//! [`CheckedLaunch`] is what a doorbell needs, and holds the memory of all
//! launches. It comes back as [`Idle`] only when the launch has ended, so there
//! are never two at once.
//!
//! **There are 248 places and 512 entries in the ring,** and launches go round in
//! both. A place is used again only by [`Idle::prepare`], so never while a
//! launch runs. Before that, its last launch is looked at once more; after it,
//! everything at the place, and every entry of the ring: each must be empty or
//! what its own last launch had. The first 248 launches find new places, and
//! for them everything behind the place must be empty instead.
//!
//! **After a launch** the words of its descriptor that we set must be as they
//! were. The others belong to the hardware, which may have used them: they are
//! told and never judged.

use core::fmt;
use core::ops::Range;

use super::channel::What;
use super::image::{Kind, MOST_PARAMETERS};
use super::launch::{self, Argument, Asked, Loaded, Pieces, Program};
use super::page_tables::MOST;
use super::page_walk::{self, Checked, Run};
use super::region::{Ours, Piece, View};

/// What is wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrong {
    /// It cannot be started as it was asked for.
    Asked(&'static str),
    Tables(page_walk::Wrong),
    /// What an address is for, and the GPU's address, which does not lead there
    /// with the right to do it.
    Address(&'static str, u64),
    /// Which piece, and its first wrong byte.
    Byte(&'static str, usize),
    /// What is wrong with a command, and the byte in the commands.
    Command(&'static str, usize),
    /// Which field of the descriptor.
    Field(&'static str),
}

impl fmt::Display for Wrong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Asked(what) => write!(f, "the launch: {what}"),
            Self::Tables(wrong) => write!(f, "the channel's page tables: {wrong}"),
            Self::Address(what, place) => {
                write!(
                    f,
                    "the launch's {what} may not be at GPU address {place:#x}"
                )
            }
            Self::Byte(piece, at) => write!(f, "the launch's {piece}, byte {at:#x}"),
            Self::Command(what, at) => write!(f, "the launch's commands, byte {at:#x}: {what}"),
            Self::Field(what) => write!(f, "the launch's descriptor: {what}"),
        }
    }
}

/// The first and the last page of the descriptors' piece, which no launch uses.
pub(super) const BANDS: [Range<usize>; 2] = [0..4096, 69_632..73_728];

/// Where the GPU sees things, and how far one launch's are from the next's.
const CODE: u64 = 268_435_456;
const BANKS: u64 = 268_500_992;
const BANK: usize = 512;
const DESCRIPTORS: u64 = 268_632_064;
const FIRST_DESCRIPTOR: usize = 4096;
const DESCRIPTOR: usize = 256;
const COMMANDS: u64 = 4_259_840;
const FIRST_COMMANDS: usize = 1024;
const LIST: usize = 128;
const WORDS: usize = 14;
const MARKS: u64 = 4_325_376;
const FIRST_MARK: usize = 128;
const MARK: usize = 64;
/// So many places there are for launches, and so many entries in the ring. The
/// first two entries of a boot are the channel's own.
const PLACES: usize = 248;
const ENTRIES: usize = 512;

/// What the channel has, and the memory that kernels may use.
pub struct Around<'a> {
    /// The channel's tables, as they were checked before it was submitted.
    pub tables: &'a Checked,
    pub ring: &'a mut Piece,
    pub commands: &'a mut Piece,
    pub marks: &'a mut Piece,
    /// Each argument must lie in one of these.
    pub data: &'a [&'a Piece],
}

/// What the page tables show, read once: before the first launch, and again with
/// each [`Idle::look`], where it must still be the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
            Some(place) => Err(Wrong::Address("tables", place)),
            None => Ok(Self { runs }),
        }
    }

    /// The first byte in a piece of what the GPU sees at a place. None unless
    /// all of it is there, in this piece, for our kernels, and past all caches.
    /// Whether the GPU may write there comes with it.
    fn find(&self, place: u64, bytes: u64, piece: &Piece) -> Option<(usize, bool)> {
        let runs = self.runs.iter().flatten();
        let (at, run) = runs
            .filter_map(|run| Some((place.checked_sub(run.place)?, run)))
            .find(|(at, run)| *at < run.length && bytes <= run.length - at)?;
        let rights = run.rights;
        if rights.privileged || rights.cached {
            return None;
        }
        let at = (run.memory + at).checked_sub(piece.address())?;
        let inside = at < piece.length() && bytes <= piece.length() - at;
        inside.then_some((at as usize, rights.write))
    }

    /// The same, which must be at this byte of the piece, and must be writable
    /// or must not be.
    fn must_be(
        &self,
        what: &'static str,
        (place, bytes): (u64, usize),
        piece: &Piece,
        at: usize,
        write: bool,
    ) -> Result<(), Wrong> {
        match self.find(place, bytes as u64, piece) {
            Some(found) if found == (at, write) => Ok(()),
            _ => Err(Wrong::Address(what, place)),
        }
    }
}

/// The memory of all launches while none is running.
#[derive(Debug)]
pub struct Idle<'a> {
    loaded: Loaded<'a>,
    shown: Shown,
    /// How many launches there were.
    count: usize,
    /// What the hardware had changed in descriptors that are written over by
    /// now.
    past: Notes,
}

/// A launch whose memory was looked at and found right.
#[derive(Debug)]
pub struct CheckedLaunch<'a> {
    memory: Idle<'a>,
    mark: Ours,
    number: u32,
    entries: u32,
    /// What the kernel may have written.
    outputs: [Option<Ours>; MOST_PARAMETERS],
}

/// What is no longer as we wrote it and is no failure: words of descriptors
/// that were used. The hardware may keep its own state there, also in words of
/// which we set other bits, and each launch gets a whole new descriptor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Notes {
    /// In how many descriptors, and one bit for each of their 64 words.
    pub descriptors: usize,
    pub words: u64,
}

impl Notes {
    /// The changed words of one more descriptor.
    fn add(&mut self, words: u64) {
        self.descriptors += usize::from(words != 0);
        self.words |= words;
    }
}

/// A word of a used descriptor that is no longer as we wrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Change {
    /// Counted from 0.
    pub launch: usize,
    pub written: u32,
    pub now: u32,
}

impl<'a> Idle<'a> {
    /// Look at code, banks and descriptors before the first launch. `clean`
    /// must clean and invalidate, so that this sees what the GPU will.
    pub(super) fn check(
        loaded: Loaded<'a>,
        tables: &Checked,
        clean: impl FnMut(Ours),
    ) -> Result<Self, Wrong> {
        let idle = Self {
            loaded,
            shown: Shown::read(tables)?,
            count: 0,
            past: Notes::default(),
        };
        idle.look(tables, clean)?;
        Ok(idle)
    }

    pub fn program(&self, name: &str) -> Option<Program<'a>> {
        let mut programs = self.loaded.programs.iter().flatten();
        programs.find(|p| p.kernel().name() == name).copied()
    }

    /// How many launches there were.
    pub const fn count(&self) -> usize {
        self.count
    }

    /// Look at everything again, while no launch runs: page tables, code, banks
    /// and bands, and that descriptors not yet used are empty. What has changed in used
    /// ones is only noted.
    pub(super) fn look(
        &self,
        tables: &Checked,
        mut clean: impl FnMut(Ours),
    ) -> Result<Notes, Wrong> {
        let pieces = &self.loaded.pieces;
        for piece in [&pieces.code, &pieces.banks, &pieces.descriptors] {
            clean(piece.memory());
        }
        let shown = Shown::read(tables)?;
        if shown != self.shown {
            return Err(Wrong::Asked("the page tables show something else now"));
        }
        for (what, place, piece, write) in [
            ("code", CODE, &pieces.code, false),
            ("constant banks", BANKS, &pieces.banks, false),
            ("descriptors", DESCRIPTORS, &pieces.descriptors, true),
        ] {
            let bytes = piece.length() as usize;
            shown.must_be(what, (place, bytes), piece, 0, write)?;
        }
        self.look_at_code()?;
        let descriptors = pieces.descriptors.view();
        for band in BANDS {
            let contents = self.loaded.contents;
            if let Some(at) = contents.difference(&descriptors, What::Bands, band) {
                return Err(Wrong::Byte("bands beside the descriptors", at));
            }
        }
        let mut notes = self.past;
        for place in 0..self.count.min(PLACES) {
            notes.add(self.look_at_used(place)?);
        }
        self.must_be_empty(self.count)?;
        Ok(notes)
    }

    /// Look at the ring, once launches have come round to places that were used:
    /// each entry must be empty or that of the last launch that had it. The
    /// first two are the business of `context_walk.rs` until they are used
    /// again.
    pub(super) fn look_at_ring(&self, ring: &Piece, clean: impl FnOnce(Ours)) -> Result<(), Wrong> {
        if self.count <= PLACES {
            return Ok(());
        }
        clean(ring.memory());
        look_at_ring(ring.view(), self.count)
    }

    fn look_at_code(&self) -> Result<(), Wrong> {
        let code = self.loaded.pieces.code.view();
        let mut free = 0;
        let wrong = |at| Err(Wrong::Byte("code", at));
        for program in self.loaded.programs.iter().flatten() {
            let (at, wanted) = (program.at(), program.kernel().code());
            if at < free || !at.is_multiple_of(128) {
                return wrong(at);
            }
            if let Some(at) = code.not_zero(free..at) {
                return wrong(at);
            }
            if let Some(at) = code.difference(at, wanted) {
                return wrong(at);
            }
            free = at + wanted.len();
        }
        match code.not_zero(free..code.length()) {
            Some(at) => wrong(at),
            None => Ok(()),
        }
    }

    /// Bank and descriptor of the last launch at a place, which has ended,
    /// against what was written. Gives one bit for each word that the hardware
    /// has changed.
    fn look_at_used(&self, place: usize) -> Result<u64, Wrong> {
        let pieces = &self.loaded.pieces;
        let bank = pieces.banks.view();
        for word in (0..BANK).step_by(4) {
            let at = place * BANK + word;
            // The copy has the descriptor first.
            let written = pieces.written(place, DESCRIPTOR + word);
            if written.is_none() || bank.word(at) != written {
                return Err(Wrong::Byte("constant banks", at));
            }
        }
        let descriptor = pieces.descriptors.view();
        let mut changed = 0;
        for word in 0..64 {
            let at = FIRST_DESCRIPTOR + place * DESCRIPTOR + word * 4;
            let written = pieces.written(place, word * 4);
            if written.is_none() {
                return Err(Wrong::Byte("descriptors", at));
            }
            changed |= u64::from(descriptor.word(at) != written) << word;
        }
        Ok(changed)
    }

    /// The first launch that has this word of its descriptor changed, of those
    /// whose descriptor is still there. After [`Self::look`], which cleans.
    pub(super) fn changed_word(&self, word: usize) -> Option<Change> {
        let pieces = &self.loaded.pieces;
        let descriptor = pieces.descriptors.view();
        (self.count.saturating_sub(PLACES)..self.count).find_map(|launch| {
            let place = launch % PLACES;
            let written = pieces.written(place, word * 4)?;
            let now = descriptor.word(FIRST_DESCRIPTOR + place * DESCRIPTOR + word * 4)?;
            (now != written).then_some(Change {
                launch,
                written,
                now,
            })
        })
    }

    /// Banks and descriptors from this launch on, as far as none had them.
    fn must_be_empty(&self, number: usize) -> Result<(), Wrong> {
        let number = number.min(PLACES);
        let pieces = &self.loaded.pieces;
        let banks = pieces.banks.view();
        if let Some(at) = banks.not_zero(number * BANK..banks.length()) {
            return Err(Wrong::Byte("constant banks", at));
        }
        let rest = FIRST_DESCRIPTOR + number * DESCRIPTOR..BANDS[1].start;
        match pieces.descriptors.view().not_zero(rest) {
            Some(at) => Err(Wrong::Byte("descriptors", at)),
            None => Ok(()),
        }
    }

    /// Write the next launch at its place, clean it, and read it again. Only then
    /// may the ring be filled up to [`CheckedLaunch::entries`].
    ///
    /// The place was never used, or its last launch has ended: while one runs,
    /// there is no [`Idle`].
    ///
    /// After an error there is no memory for another launch.
    pub fn prepare(
        mut self,
        asked: &Asked<'_>,
        around: Around<'_>,
        mut clean: impl FnMut(Ours),
    ) -> Result<CheckedLaunch<'a>, Wrong> {
        self.must_be_empty(self.count)?;
        if self.program(asked.program.kernel().name()) != Some(asked.program) {
            return Err(Wrong::Asked("its program is not in this memory"));
        }
        let Around {
            tables: _,
            ring,
            commands,
            marks,
            data,
        } = around;
        let number = self.count;
        let place = number % PLACES;
        let was_used = number != place;
        if was_used {
            // What the GPU did there must not be lost, nor come out of the
            // CPU's caches later.
            clean_place(&self.loaded.pieces, commands, marks, place, &mut clean)?;
            let words = self.look_at_used(place)?;
            self.past.add(words);
        }
        let pieces = &mut self.loaded.pieces;
        launch::write(pieces, number, asked, [commands, ring, marks]).map_err(Wrong::Asked)?;
        let pieces = &self.loaded.pieces;
        if was_used {
            clean_place(pieces, commands, marks, place, &mut clean)?;
            clean(ring.memory());
        } else {
            for piece in [&pieces.banks, &pieces.descriptors, commands, ring, marks] {
                clean(piece.memory());
            }
        }
        let look = Look {
            shown: self.shown,
            pieces,
            number,
            place,
            asked,
            ring,
            commands,
            marks,
            data,
        };
        let outputs = look.at_everything()?;
        let mark = marks.part(FIRST_MARK + place * MARK, 16);
        self.count += 1;
        Ok(CheckedLaunch {
            mark: mark.ok_or(Wrong::Asked("no place for its mark"))?,
            number: asked.number,
            entries: ((number + 3) % ENTRIES) as u32,
            outputs,
            memory: self,
        })
    }
}

/// Clean what one place has, and nothing else.
fn clean_place(
    pieces: &Pieces,
    commands: &Piece,
    marks: &Piece,
    place: usize,
    mut clean: impl FnMut(Ours),
) -> Result<(), Wrong> {
    for (piece, start, bytes) in [
        (&pieces.banks, place * BANK, BANK),
        (
            &pieces.descriptors,
            FIRST_DESCRIPTOR + place * DESCRIPTOR,
            DESCRIPTOR,
        ),
        (commands, FIRST_COMMANDS + place * LIST, LIST),
        (marks, FIRST_MARK + place * MARK, MARK),
    ] {
        let part = piece.part(start, bytes);
        clean(part.ok_or(Wrong::Asked("no such place for a launch"))?);
    }
    Ok(())
}

/// See [`Idle::look_at_ring`].
fn look_at_ring(ring: View<'_>, launches: usize) -> Result<(), Wrong> {
    // Counted without going round, with the channel's own two before launches.
    let last = launches + 1;
    for entry in 0..ENTRIES {
        let wanted = match last.checked_sub(entry) {
            None => [0; 2],
            Some(since) => match (last - since % ENTRIES).checked_sub(2) {
                None => continue,
                Some(launch) => {
                    let list = FIRST_COMMANDS + launch % PLACES * LIST;
                    [COMMANDS as u32 + list as u32, WORDS as u32 * 1024]
                }
            },
        };
        let at = entry * 8;
        if [ring.word(at), ring.word(at + 4)] != wanted.map(Some) {
            return Err(Wrong::Byte("ring", at));
        }
    }
    Ok(())
}

impl<'a> CheckedLaunch<'a> {
    /// Up to where the ring is ready, this launch's entry included: the entry
    /// behind it. After the last one of the ring that is entry 0.
    pub const fn entries(&self) -> u32 {
        self.entries
    }
    /// The line with its mark, and the number that must come in its first word.
    pub const fn mark(&self) -> (Ours, u32) {
        (self.mark, self.number)
    }
    /// What the kernel may have written.
    pub fn outputs(&self) -> impl Iterator<Item = Ours> + '_ {
        self.outputs.iter().flatten().copied()
    }
    /// The memory in which the hardware may have changed its own words.
    pub const fn descriptors(&self) -> Ours {
        self.memory.loaded.pieces.descriptors.memory()
    }
    /// Only for the finish sequence, when it has come to its end.
    pub(super) fn ended(self) -> Idle<'a> {
        self.memory
    }
}

/// A descriptor from which fields are taken. What is left must be zero.
struct Bits([u32; DESCRIPTOR / 4]);

impl Bits {
    fn take(&mut self, first: usize, last: usize) -> u64 {
        let mut value = 0;
        for bit in (first..=last).rev() {
            let word = self.0.get_mut(bit / 32);
            let found = word.map_or(0, |word| {
                let found = *word >> (bit % 32) & 1;
                *word &= !(1 << (bit % 32));
                found
            });
            value = value * 2 + u64::from(found);
        }
        value
    }
}

/// What commands do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Deed {
    /// Start what a descriptor says, after dropping any old copy of it.
    Start {
        descriptor: u64,
    },
    WaitForIdle,
    /// Write back the shader's data caches, and drop what is in them.
    WriteBack,
    /// Number and time, 16 bytes, after writing everything out.
    Report {
        place: u64,
        number: u64,
    },
}

/// Everything about one launch.
struct Look<'a> {
    shown: Shown,
    pieces: &'a Pieces,
    number: usize,
    place: usize,
    asked: &'a Asked<'a>,
    ring: &'a Piece,
    commands: &'a Piece,
    marks: &'a Piece,
    data: &'a [&'a Piece],
}

impl Look<'_> {
    /// Its place had another launch before.
    const fn was_used(&self) -> bool {
        self.number != self.place
    }

    fn at_everything(&self) -> Result<[Option<Ours>; MOST_PARAMETERS], Wrong> {
        let list = self.entry()?;
        let [first, second, third, last] = self.commands(list)?;
        // Decision 14: this order and no other.
        let (
            Some(Deed::Start { descriptor }),
            Some(Deed::WaitForIdle),
            Some(Deed::WriteBack),
            Some(Deed::Report { place, number }),
        ) = (first, second, third, last)
        else {
            return Err(Wrong::Command("they do something else", list));
        };
        self.mark(place, number)?;
        self.descriptor(descriptor)?;
        self.arguments()
    }

    /// The ring leads to our list, and to nothing after it: no other entry is
    /// one that the GPU has not read.
    fn entry(&self) -> Result<usize, Wrong> {
        const NAME: &str = "ring";
        let view = self.ring.view();
        let at = (self.number + 2) % ENTRIES * 8;
        let (Some(low), Some(high)) = (view.word(at), view.word(at + 4)) else {
            return Err(Wrong::Byte(NAME, at));
        };
        // Bits 0 to 7: more of the address. From 10 on: how many words.
        if high as usize != WORDS * 1024 {
            return Err(Wrong::Byte(NAME, at + 4));
        }
        if self.was_used() {
            look_at_ring(view, self.number + 1)?;
        } else if let Some(at) = view.not_zero(at + 8..view.length()) {
            return Err(Wrong::Byte(NAME, at));
        }
        let list = FIRST_COMMANDS + self.place * LIST;
        let place = (low.into(), LIST);
        let what = "commands";
        self.shown
            .must_be(what, place, self.commands, list, false)?;
        // The place of the first is fixed, too.
        if place.0 != COMMANDS + list as u64 {
            return Err(Wrong::Address(what, place.0));
        }
        Ok(list)
    }

    fn commands(&self, start: usize) -> Result<[Option<Deed>; 4], Wrong> {
        let view = self.commands.view();
        let end = start + WORDS * 4;
        let rest = if self.was_used() {
            start + LIST
        } else {
            view.length()
        };
        if let Some(at) = view.not_zero(end..rest) {
            return Err(Wrong::Command("something behind them", at));
        }
        let mut deeds = [None; 4];
        let mut free = deeds.iter_mut();
        let mut at = start;
        while at < end {
            let wrong = |what| Err(Wrong::Command(what, at));
            let Some(header) = view.word(at) else {
                return wrong("they end too late");
            };
            // Bits 29 to 31: values for methods in a row. 16 to 28: how many.
            // 13 to 15: subchannel. 0 to 11: method, in words.
            let count = (header >> 16) as usize % 8192;
            let method = header % 4096 * 4;
            if header >> 29 != 1 || header >> 12 & 1 != 0 || at + 4 + count * 4 > end {
                return wrong("a header of another kind");
            }
            if header >> 13 & 7 != 1 {
                return wrong("not for the compute class");
            }
            let value = |number: usize| view.word(at + 4 + number * 4).unwrap_or(u32::MAX);
            let mut next = at + 4 + count * 4;
            let deed = match (method, count) {
                // Its address without 8 bits, then method 704 with action 3:
                // drop, copy, schedule.
                (692, 1) => {
                    let start = 536_870_912 + 65_536 + 8192 + 704 / 4;
                    if (view.word(next), view.word(next + 4)) != (Some(start), Some(3)) {
                        return wrong("a descriptor that is not started as ours are");
                    }
                    next += 8;
                    let descriptor = u64::from(value(0)) * 256;
                    Deed::Start { descriptor }
                }
                (272, 1) if value(0) == 0 => Deed::WaitForIdle,
                // Bit 4: data. Bit 2: write back. Neither code nor constants.
                (540, 1) if value(0) == 16 + 4 => Deed::WriteBack,
                // Release, no interrupt, four words, with a flush, no sum.
                (344, 5) if value(4) == 0 => Deed::Report {
                    number: u64::from(value(0)) + (u64::from(value(1)) << 32),
                    place: u64::from(value(2)) + (u64::from(value(3)) << 32),
                },
                _ => return wrong("a method or a value that we do not know"),
            };
            let Some(free) = free.next() else {
                return wrong("they do too much");
            };
            *free = Some(deed);
            at = next;
        }
        Ok(deeds)
    }

    /// The mark goes to its own line, where nothing is yet.
    fn mark(&self, place: u64, number: u64) -> Result<(), Wrong> {
        const NAME: &str = "mark";
        let at = FIRST_MARK + self.place * MARK;
        self.shown
            .must_be(NAME, (place, 16), self.marks, at, true)?;
        if place != MARKS + at as u64 {
            return Err(Wrong::Address(NAME, place));
        }
        if number == 0 || number != u64::from(self.asked.number) {
            return Err(Wrong::Command("another number for its mark", at));
        }
        let marks = self.marks.view();
        let rest = if self.was_used() {
            at + MARK
        } else {
            marks.length()
        };
        match marks.not_zero(at..rest) {
            Some(at) => Err(Wrong::Byte("marks", at)),
            None => Ok(()),
        }
    }

    fn descriptor(&self, place: u64) -> Result<(), Wrong> {
        let at = FIRST_DESCRIPTOR + self.place * DESCRIPTOR;
        let piece = &self.pieces.descriptors;
        self.shown
            .must_be("descriptor", (place, DESCRIPTOR), piece, at, true)?;
        let mut bits = Bits([0; DESCRIPTOR / 4]);
        for (at, word) in (at..).step_by(4).zip(&mut bits.0) {
            let found = piece.view().word(at);
            *word = found.ok_or(Wrong::Byte("descriptors", at))?;
        }
        let kernel = self.asked.program.kernel();
        let [blocks_x, blocks_y, blocks_z] = self.asked.blocks.map(u64::from);
        let [threads_x, threads_y, threads_z] = self.asked.threads.map(u64::from);
        for (what, first, last, wanted) in [
            ("no caching of data in the SM", 134, 134, 1),
            ("texture headers are kept", 186, 186, 1),
            ("samplers are kept", 187, 187, 1),
            ("textures are kept", 188, 188, 1),
            ("old data is kept", 189, 189, 1),
            ("old code is kept", 190, 190, 1),
            ("old constants are kept", 191, 191, 1),
            ("no barrier for system memory before it", 368, 369, 1),
            ("a limit for calls", 378, 378, 1),
            ("blocks in x", 384, 415, blocks_x),
            ("blocks in y", 416, 431, blocks_y),
            ("blocks in z", 448, 463, blocks_z),
            ("not version 3.0", 576, 579, 0),
            ("not version 3.0", 580, 583, 3),
            ("threads in x", 592, 607, threads_x),
            ("threads in y", 608, 623, threads_y),
            ("threads in z", 624, 639, threads_z),
            // One bit for each of 8 banks.
            ("other banks than bank 0", 640, 647, 1),
            ("registers", 648, 656, kernel.registers().into()),
            ("barriers", 763, 767, kernel.barriers().into()),
            ("bank 0 may be an old one", 1074, 1074, 1),
        ] {
            if bits.take(first, last) != wanted {
                return Err(Wrong::Field(what));
            }
        }
        let code = bits.take(1536, 1584);
        let bank = bits.take(1024, 1072);
        let bank_bytes = bits.take(1075, 1087) * 16;
        if bits.0.iter().any(|word| *word != 0) {
            return Err(Wrong::Field("a bit that no launch of ours sets"));
        }
        if kernel.shared() != 0 {
            return Err(Wrong::Field("no shared memory for a kernel that has some"));
        }
        self.code(code)?;
        self.bank(bank, bank_bytes)
    }

    fn code(&self, place: u64) -> Result<(), Wrong> {
        let program = &self.asked.program;
        let wanted = program.kernel().code();
        let piece = &self.pieces.code;
        let whole = (place, wanted.len());
        self.shown
            .must_be("code", whole, piece, program.at(), false)?;
        if !place.is_multiple_of(128) || wanted.is_empty() {
            return Err(Wrong::Address("code", place));
        }
        match piece.view().difference(program.at(), wanted) {
            Some(at) => Err(Wrong::Byte("code", at)),
            None => Ok(()),
        }
    }

    /// Bank 0, all of it.
    fn bank(&self, place: u64, bytes: u64) -> Result<(), Wrong> {
        const NAME: &str = "constant bank";
        let start = self.place * BANK;
        let piece = &self.pieces.banks;
        self.shown
            .must_be(NAME, (place, BANK), piece, start, false)?;
        let mut words = [0; BANK / 4];
        for (free, count) in words.iter_mut().zip(self.asked.threads) {
            *free = count;
        }
        for (free, count) in words.iter_mut().skip(3).zip(self.asked.blocks) {
            *free = count;
        }
        // Words 10, 70 and 71 are the beginning of the stack and what is added
        // to every address. That is inferred, not documented. All three are 0,
        // as is all that has no meaning for us. Parameters begin at word 88.
        let mut end = 88;
        let kinds = self.asked.program.kernel().parameters();
        let mut arguments = self.asked.arguments.iter();
        for kind in kinds {
            let long = match (kind, arguments.next()) {
                (
                    Kind::Address,
                    Some(Argument::Input { place, .. } | Argument::Output { place, .. }),
                ) => *place,
                (Kind::Number, Some(Argument::Number(number))) => u64::from(*number),
                _ => return Err(Wrong::Asked("not the arguments of this kernel")),
            };
            let halves = [long as u32, (long >> 32) as u32];
            for half in halves.iter().take(kind.bytes() as usize / 4) {
                let free = words.get_mut(end);
                *free.ok_or(Wrong::Asked("too many arguments"))? = *half;
                end += 1;
            }
        }
        if arguments.next().is_some() {
            return Err(Wrong::Asked("not the arguments of this kernel"));
        }
        let used = (end * 4) as u64;
        if bytes < used || bytes >= used + 16 || bytes > BANK as u64 {
            return Err(Wrong::Field("the length of bank 0"));
        }
        for (at, word) in (start..).step_by(4).zip(words) {
            if piece.view().word(at) != Some(word) {
                return Err(Wrong::Byte("constant banks", at));
            }
        }
        Ok(())
    }

    /// Every address that the kernel gets leads to memory for data, with the
    /// right to do it, and to none of the launch's or the channel's own. The
    /// kernel writes nowhere where it reads something else.
    fn arguments(&self) -> Result<[Option<Ours>; MOST_PARAMETERS], Wrong> {
        const NAME: &str = "argument";
        let own = [
            &self.pieces.code,
            &self.pieces.banks,
            &self.pieces.descriptors,
            self.ring,
            self.commands,
            self.marks,
        ];
        if self.asked.program.kernel().name() == "mv_panel" {
            self.product()?;
        }
        let mut outputs = [None; MOST_PARAMETERS];
        let mut free = outputs.iter_mut();
        for (number, argument) in self.asked.arguments.iter().enumerate() {
            let (place, bytes, write) = match *argument {
                Argument::Number(_) => continue,
                Argument::Input { place, bytes } => (place, bytes, false),
                Argument::Output { place, bytes } => (place, bytes, true),
            };
            let wrong = Err(Wrong::Address(NAME, place));
            if bytes == 0 || !bytes.is_multiple_of(4) || !place.is_multiple_of(4) {
                return wrong;
            }
            let found = self.data.iter().find_map(|piece| {
                let found = self.shown.find(place, bytes, piece)?;
                Some((piece, found))
            });
            let Some((piece, (at, writable))) = found else {
                return wrong;
            };
            let is_own = own.iter().any(|own| own.address() == piece.address());
            if is_own || write && !writable {
                return wrong;
            }
            if !write {
                continue;
            }
            for (other, argument) in self.asked.arguments.iter().enumerate() {
                let (Argument::Input { place: a, bytes: b }
                | Argument::Output { place: a, bytes: b }) = *argument
                else {
                    continue;
                };
                // Saturating: a wrong one is refused in its own turn.
                let apart = a.saturating_add(b) <= place || place + bytes <= a;
                if other != number && !apart {
                    return Err(Wrong::Address("output over another argument", place));
                }
            }
            if let Some(free) = free.next() {
                *free = piece.part(at, bytes as usize);
            }
        }
        Ok(outputs)
    }
}

impl Look<'_> {
    /// The matrix product finds the end of its memory by rows and columns, so
    /// they must be those of the memory that was looked up: 2 bytes for each
    /// weight, 4 for each number of the two vectors. A row for each of 128
    /// threads of a block, four columns at once.
    fn product(&self) -> Result<(), Wrong> {
        let [Argument::Input {
            place: weights,
            bytes: of_weights,
        }, Argument::Input {
            place: input,
            bytes: of_input,
        }, Argument::Output {
            bytes: of_output, ..
        }, Argument::Number(rows), Argument::Number(cols)] = *self.asked.arguments
        else {
            return Err(Wrong::Asked("not the arguments of a matrix product"));
        };
        let (rows, cols) = (u64::from(rows), u64::from(cols));
        let fits = rows > 0
            && cols > 0
            && rows.is_multiple_of(128)
            && cols.is_multiple_of(4)
            && self.asked.threads == [128, 1, 1]
            && self.asked.blocks.map(u64::from) == [rows / 128, 1, 1]
            // Below 2^64: both are below 2^32.
            && Some(of_weights) == (rows * cols).checked_mul(2)
            && of_input == cols * 4
            && of_output == rows * 4;
        if !fits {
            return Err(Wrong::Asked("rows and columns are not those of its memory"));
        }
        // It reads 256 bytes of weights in a row, and 16 of the vector.
        if !weights.is_multiple_of(256) {
            return Err(Wrong::Address("matrix", weights));
        }
        if !input.is_multiple_of(16) {
            return Err(Wrong::Address("vector", input));
        }
        Ok(())
    }
}

/// Look at the memory of a launch again, as [`Idle::prepare`] does.
#[cfg(test)]
pub(super) fn look_again(
    launch: &CheckedLaunch<'_>,
    asked: &Asked<'_>,
    around: Around<'_>,
) -> Result<(), Wrong> {
    let look = Look {
        shown: Shown::read(around.tables)?,
        pieces: &launch.memory.loaded.pieces,
        number: launch.memory.count - 1,
        place: (launch.memory.count - 1) % PLACES,
        asked,
        ring: around.ring,
        commands: around.commands,
        marks: around.marks,
        data: around.data,
    };
    look.at_everything().map(drop)
}

/// The mark's four words, as they are in memory: the number, a word that is
/// 0, and a time. **That the last two are nanoseconds is inferred.** Clean and
/// invalidate before.
pub(super) fn time_of(marks: View<'_>, launch: usize) -> Option<u64> {
    marks.long(launch % PLACES * MARK + FIRST_MARK + 8)
}
