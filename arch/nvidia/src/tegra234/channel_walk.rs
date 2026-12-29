// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Reads the finished memory of the first channel, as the GPU will, and says
//! whether every byte of it is right.
//!
//! It gets no value from `channel.rs` or `commands.rs`: it states them itself,
//! in decimal, as NVIDIA's driver and manuals have them (`sources.md` of
//! OpenSpec `orin-ga10b-compute-v1`). So a slip in the one is not repeated in
//! the other. The commands it reads one by one, follows what they would do, and
//! demands that this is one mark, then one copy and one mark, all of it at
//! places that the page tables show with the right to do it.
//!
//! [`CheckedChannel`] is the only thing that gives out the addresses of this
//! memory, and holds it. From then on the CPU can write only how far the ring
//! is filled, and the source before the second case's copy.

use core::fmt;

use super::channel::{Built, Contents, Pieces, What, NAMES};
use super::commands::Form;
use super::page_tables::Rights;
use super::page_walk::{self, Checked, Run};
use super::pmu_walk::{compare_from, halves, space_words};
use super::region::{Ours, Piece, View};

/// What is wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrong {
    Tables(page_walk::Wrong),
    /// Something else than our pieces is there for the GPU.
    Shown(u64),
    /// A piece does not lie where it may.
    Place(&'static str, u64),
    /// Which piece, and the first wrong byte.
    Byte(&'static str, usize),
    /// What is wrong with a command, and where it is in its piece.
    Command(&'static str, usize),
}

impl fmt::Display for Wrong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tables(wrong) => write!(f, "its page tables: {wrong}"),
            Self::Shown(place) => write!(
                f,
                "its page tables show other memory, GPU address {place:#x}"
            ),
            Self::Place(piece, at) => write!(f, "its {piece} may not lie at {at:#x}"),
            Self::Byte(piece, at) => write!(f, "its {piece}, byte {at:#x}"),
            Self::Command(what, at) => write!(f, "its commands, byte {at:#x}: {what}"),
        }
    }
}

/// Where the GPU sees things: 4 MiB and what follows, and in BAR2.
const RING: u64 = 4_194_304;
const COMMANDS: u64 = 4_259_840;
const MARKS: u64 = 4_325_376;
const SOURCE: u64 = 4_456_448;
const TARGET: u64 = 4_718_592;
const BUFFER: u64 = 2_097_152;
/// Bytes of the copy, and of each band.
const DATA: usize = 65_536;
/// Where the first address above the region is.
const HIGH: u64 = 10_737_418_240;

const NAMED: usize = NAMES.len();

/// Memory of the first channel that was looked at and found right.
#[derive(Debug)]
pub struct CheckedChannel {
    pieces: Pieces,
    own: Checked,
    of_bar2: Checked,
    contents: Contents,
    form: Form,
    /// What the data of the source must be.
    source: What,
}

/// What is no longer as it was before the submit, and is no failure: the chip
/// may write there.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct After {
    /// The first changed byte of the channel's own page where we know no use.
    pub user: Option<usize>,
    /// Up to where the chip says it has read the ring.
    pub get: Option<u32>,
    /// The first two words of the method buffer, and its first changed byte.
    pub buffer: [Option<u32>; 2],
    pub buffer_changed: Option<usize>,
}

impl CheckedChannel {
    /// `inside` is the region, without its guards. `clean` must clean and
    /// invalidate, so that this sees what the GPU will.
    pub(super) fn check(
        built: Built,
        contents: Contents,
        form: Form,
        inside: (u64, u64),
        mut clean: impl FnMut(Ours),
    ) -> Result<Self, Wrong> {
        let Built {
            pieces,
            own,
            of_bar2,
        } = built;
        for piece in pieces.each() {
            clean(piece.memory());
        }
        let own = Checked::new(own, &mut clean).map_err(Wrong::Tables)?;
        let of_bar2 = Checked::new(of_bar2, &mut clean).map_err(Wrong::Tables)?;
        let walked = Self {
            pieces,
            own,
            of_bar2,
            contents,
            form,
            source: What::First,
        };
        walked.look_at_places(inside)?;
        walked.look_at_tables()?;
        walked.look_at_structures(0)?;
        walked.look_at_commands()?;
        walked.look_at_data()?;
        if let Some(at) = walked.target_difference(What::Untouched) {
            return Err(Wrong::Byte(NAMES[8], at));
        }
        let zeros = [
            &walked.pieces.user,
            &walked.pieces.marks,
            &walked.pieces.buffer,
        ];
        for (piece, name) in zeros.into_iter().zip([NAMES[2], NAMES[6], NAMES[10]]) {
            let view = piece.view();
            if let Some(at) = view.not_zero(0..view.length()) {
                return Err(Wrong::Byte(name, at));
            }
        }
        Ok(walked)
    }

    /// What the GPU gets by its address in memory.
    pub(super) const fn runlist(&self) -> u64 {
        self.pieces.runlist.address()
    }
    pub(super) const fn bar2_block(&self) -> u64 {
        self.pieces.bar2.address()
    }
    /// The roots of the channel's page tables, and of BAR2's.
    pub(super) const fn roots(&self) -> [u64; 2] {
        [self.own.address(), self.of_bar2.address()]
    }

    pub(super) fn each(&self) -> [&Piece; NAMED] {
        self.pieces.each()
    }
    pub(super) const fn tables(&self) -> [Ours; 2] {
        [self.own.memory(), self.of_bar2.memory()]
    }

    /// Everything lies in the region, but the source may lie above it: then
    /// nobody may write there. What a table does not show must be named by a
    /// whole page.
    fn look_at_places(&self, (start, end): (u64, u64)) -> Result<(), Wrong> {
        for (piece, name) in self.pieces.each().into_iter().zip(NAMES) {
            let first = piece.address();
            let last = first + piece.length();
            let in_region = start <= first && last <= end && !piece.is_read_only();
            let above =
                name == NAMES[7] && piece.is_read_only() && first >= HIGH && last <= 1 << 37;
            if !(in_region || above) || !first.is_multiple_of(4096) {
                return Err(Wrong::Place(name, first));
            }
        }
        Ok(())
    }

    fn look_at_tables(&self) -> Result<(), Wrong> {
        let run = |place, piece: &Piece, write| Run {
            place,
            memory: piece.address(),
            length: piece.length(),
            rights: Rights {
                write,
                privileged: false,
                cached: false,
            },
        };
        let own = [
            run(RING, &self.pieces.ring, false),
            run(COMMANDS, &self.pieces.commands, false),
            run(MARKS, &self.pieces.marks, true),
            run(SOURCE, &self.pieces.source, false),
            run(TARGET, &self.pieces.target, true),
        ];
        let of_bar2 = [run(BUFFER, &self.pieces.buffer, true)];
        shows(&self.own, &own)?;
        shows(&self.of_bar2, &of_bar2)
    }

    /// Everything the GPU finds by an address in memory, and the ring. In the
    /// channel's instance block only from `start` on: what is before, the chip
    /// changes when it takes the channel off.
    fn look_at_structures(&self, start: usize) -> Result<(), Wrong> {
        let pieces = &self.pieces;
        let [own, of_bar2] = self.roots();
        let instance = instance_words(own);
        let skipped = instance.iter().filter(|(at, _)| *at < start).count();
        let [low, high] = halves(of_bar2);
        let bar2 = [(512, low + 3 + 4 + 1024 + 2048), (516, high)];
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
        // Ten words of commands, then 24 or 18 of them 256 bytes further on.
        let ring = [
            (0, 4_259_840),
            (4, 10 * 1024),
            (8, 4_259_840 + 256),
            (12, self.second_words() * 1024),
        ];
        type Expected<'a> = (&'a Piece, &'static str, usize, &'a [(usize, u32)]);
        let all: [Expected<'_>; 4] = [
            (&pieces.instance, NAMES[0], start, &instance[skipped..]),
            (&pieces.bar2, NAMES[1], 0, &bar2),
            (&pieces.runlist, NAMES[3], 0, &runlist),
            (&pieces.ring, NAMES[4], 0, &ring),
        ];
        for (piece, name, start, words) in all {
            if let Some(at) = compare_from(start, piece.view(), words) {
                return Err(Wrong::Byte(name, at));
            }
        }
        Ok(())
    }

    const fn second_words(&self) -> u32 {
        match self.form {
            Form::HostMark => 24,
            Form::OwnMark => 18,
        }
    }

    /// Read the commands as the chip will, and see that they do what we want
    /// and nothing else.
    fn look_at_commands(&self) -> Result<(), Wrong> {
        let [first, second] = self.contents.numbers();
        let view = self.pieces.commands.view();
        let mark = |place, number, idle, by_engine| Deed::Mark {
            place,
            number,
            idle,
            by_engine,
        };
        let copy = Deed::Copy {
            source: SOURCE + DATA as u64,
            target: TARGET + DATA as u64,
            bytes: DATA as u64,
        };
        let by_engine = self.form == Form::OwnMark;
        let end = mark(MARKS + 64, second, true, by_engine);
        let lists: [(usize, u32, [Option<Deed>; 2]); 2] = [
            (0, 10, [Some(mark(MARKS, first, false, false)), None]),
            (256, self.second_words(), [Some(copy), Some(end)]),
        ];
        let mut free = 0;
        for (start, words, wanted) in lists {
            if let Some(at) = view.not_zero(free..start) {
                return Err(Wrong::Command("something that is in no list", at));
            }
            let end = start + words as usize * 4;
            let deeds = Reader::new(view).read(start..end)?;
            for deed in deeds.iter().flatten() {
                self.may_be_done(deed)
                    .map_err(|what| Wrong::Command(what, start))?;
            }
            if deeds != wanted {
                return Err(Wrong::Command("they do something else", start));
            }
            free = end;
        }
        match view.not_zero(free..view.length()) {
            Some(at) => Err(Wrong::Command("something that is in no list", at)),
            None => Ok(()),
        }
    }

    /// Whether the page tables permit all of it.
    fn may_be_done(&self, deed: &Deed) -> Result<(), &'static str> {
        let shown = |place: u64, bytes: u64, write: bool| {
            let mut found = false;
            let walk = self.own.list(|run| {
                let inside = place
                    .checked_sub(run.place)
                    .is_some_and(|at| at <= run.length && bytes <= run.length - at);
                found |= inside && (run.rights.write || !write);
            });
            walk.is_ok() && found
        };
        match *deed {
            Deed::Mark { place, .. } if !place.is_multiple_of(4) || !shown(place, 4, true) => {
                Err("a mark where nothing may be written")
            }
            Deed::Copy { source, bytes, .. } if !shown(source, bytes, false) => {
                Err("a copy from where nothing is shown")
            }
            Deed::Copy { target, bytes, .. } if !shown(target, bytes, true) => {
                Err("a copy to where nothing may be written")
            }
            _ => Ok(()),
        }
    }

    /// Source and target with their bands, and the pages beside the method
    /// buffer. Not the target's data.
    fn look_at_data(&self) -> Result<(), Wrong> {
        let pieces = &self.pieces;
        let data = DATA..2 * DATA;
        let bands = [0..DATA, 2 * DATA..3 * DATA];
        let page = 0..4096;
        let all = [
            (&pieces.source, 7, What::Bands, bands[0].clone()),
            (&pieces.source, 7, self.source, data.clone()),
            (&pieces.source, 7, What::Bands, bands[1].clone()),
            (&pieces.target, 8, What::Bands, bands[0].clone()),
            (&pieces.target, 8, What::Bands, bands[1].clone()),
            (&pieces.before, 9, What::Bands, page.clone()),
            (&pieces.behind, 11, What::Bands, page),
        ];
        for (piece, name, what, range) in all {
            if let Some(at) = self.contents.difference(&piece.view(), what, range) {
                return Err(Wrong::Byte(NAMES[name], at));
            }
        }
        Ok(())
    }

    /// The first byte of the target's data that is not like this. Clean before.
    pub(super) fn target_difference(&self, what: What) -> Option<usize> {
        let data = DATA..2 * DATA;
        self.contents
            .difference(&self.pieces.target.view(), what, data)
    }

    /// Of the target's lines of 64 bytes: how many are like the source in
    /// memory, how many like what the CPU wrote over it, and the first that is
    /// neither.
    pub(super) fn count_lines(&self) -> (usize, usize, Option<usize>) {
        let view = self.pieces.target.view();
        let mut counts = [0; 2];
        let mut other = None;
        for line in (DATA..2 * DATA).step_by(64) {
            let like = [What::First, What::Second].map(|what| {
                let range = line..line + 64;
                self.contents.difference(&view, what, range).is_none()
            });
            match like {
                [true, _] => counts[0] += 1,
                [_, true] => counts[1] += 1,
                _ => other = other.or(Some(line)),
            }
        }
        (counts[0], counts[1], other)
    }

    /// The memory of source and target.
    pub(super) const fn target(&self) -> Ours {
        self.pieces.target.memory()
    }
    pub(super) const fn first_of_target(&self) -> u64 {
        self.pieces.target.address() + DATA as u64
    }

    /// For the second case: write over the source's data, and clean nothing.
    pub(super) fn write_over_source(&mut self) {
        for at in (DATA..2 * DATA).step_by(8) {
            let long = self.contents.long(What::Second, at);
            for (at, word) in (at..).step_by(4).zip(halves(long)) {
                // Always inside.
                let _ = self.pieces.source.put(at, word);
            }
        }
        self.source = What::Second;
    }

    /// The line of the channel's own page that we and the chip both write.
    /// Clean and invalidate it before and after [`Self::fill_ring_up_to`].
    pub(super) fn shared_line(&self) -> Option<Ours> {
        self.pieces.user.part(136, 8)
    }
    /// How many entries of the ring are ready.
    pub(super) fn fill_ring_up_to(&mut self, entries: u32) -> Option<()> {
        self.pieces.user.put(140, entries)
    }
    /// How many the chip has read, as far as it has said.
    pub(super) fn read_up_to(&self) -> Option<u32> {
        self.pieces.user.view().word(136)
    }
    pub(super) const fn user(&self) -> View<'_> {
        self.pieces.user.view()
    }

    /// The memory of mark A or B, the number in it, and the one that must come.
    pub(super) fn mark_line(&self, which: usize) -> Option<Ours> {
        self.pieces.marks.part(which * 64, 4)
    }
    pub(super) fn mark(&self, which: usize) -> Option<u32> {
        self.pieces.marks.view().word(which * 64)
    }
    pub(super) fn number(&self, which: usize) -> Option<u32> {
        self.contents.numbers().get(which).copied()
    }

    /// Look at everything again, after the channel was taken off. Clean first.
    /// The first error is what must not have changed. Whether the target is
    /// right is another question.
    pub(super) fn after(&self) -> (After, Result<(), Wrong>) {
        let user = self.pieces.user.view();
        // Its first 512 bytes are the chip's. In there we know the words 16 to
        // 19, 22 to 24, 34 and our 35.
        let mut unknown = [0..64, 80..88, 100..136, 144..512].into_iter();
        let buffer = self.pieces.buffer.view();
        let after = After {
            user: unknown.find_map(|range| user.not_zero(range)),
            get: self.read_up_to(),
            buffer: [buffer.word(0), buffer.word(4)],
            buffer_changed: buffer.not_zero(0..buffer.length()),
        };
        (after, self.look_again())
    }

    fn look_again(&self) -> Result<(), Wrong> {
        self.look_at_tables()?;
        self.look_at_structures(512)?;
        self.look_at_commands()?;
        self.look_at_data()?;
        let user = self.pieces.user.view();
        if let Some(at) = user.not_zero(512..user.length()) {
            return Err(Wrong::Byte(NAMES[2], at));
        }
        // Beside the two numbers the marks' page stays empty.
        let marks = self.pieces.marks.view();
        for range in [4..64, 68..marks.length()] {
            if let Some(at) = marks.not_zero(range) {
                return Err(Wrong::Byte(NAMES[6], at));
            }
        }
        // The chip may keep something of its own in the method buffer. But
        // methods in there, whose count is its first word, are left over from
        // a fault.
        match self.pieces.buffer.view().word(0) {
            Some(0) => Ok(()),
            _ => Err(Wrong::Byte(NAMES[10], 0)),
        }
    }

    /// The structures and commands alone, as in the first look.
    #[cfg(test)]
    pub(super) fn look(&self, start: usize) -> Result<(), Wrong> {
        self.look_at_structures(start)?;
        self.look_at_commands()
    }
}

/// Whether the tables show exactly this.
fn shows(tables: &Checked, wanted: &[Run]) -> Result<(), Wrong> {
    let mut wanted = wanted.iter();
    let mut other = None;
    let walk = tables.list(|run| {
        if wanted.next() != Some(&run) {
            other = other.or(Some(run.place));
        }
    });
    walk.map_err(Wrong::Tables)?;
    match other.or(wanted.next().map(|run| run.place)) {
        Some(place) => Err(Wrong::Shown(place)),
        None => Ok(()),
    }
}

/// All words of the channel's instance block that are not zero.
fn instance_words(root: u64) -> [(usize, u32); 11 + 69] {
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
    let spaces = space_words(root);
    let mut words = [(0, 0); 11 + 69];
    let mut free = words.iter_mut();
    let method_buffer = [(544, 2_097_152)];
    let all = host.iter().chain(&spaces[..3]).chain(&method_buffer);
    for word in all.chain(&spaces[3..]) {
        if let Some(free) = free.next() {
            *free = *word;
        }
    }
    words
}

/// What commands do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Deed {
    Mark {
        place: u64,
        number: u32,
        /// Only when the copy has ended.
        idle: bool,
        by_engine: bool,
    },
    Copy {
        source: u64,
        target: u64,
        bytes: u64,
    },
}

/// Follows commands word by word, and remembers what was set.
struct Reader<'a> {
    commands: View<'a>,
    /// Address low and high, number low and high.
    host: [Option<u32>; 4],
    is_copy_engine: bool,
    /// Address high and low, number.
    own_mark: [Option<u32>; 3],
    /// Source and target, each high and low, two distances, bytes, lines.
    copy: [Option<u32>; 8],
    deeds: [Option<Deed>; 2],
    count: usize,
}

const fn long(high: u32, low: u32) -> u64 {
    high as u64 * (1 << 32) + low as u64
}

impl<'a> Reader<'a> {
    const fn new(commands: View<'a>) -> Self {
        Self {
            commands,
            host: [None; 4],
            is_copy_engine: false,
            own_mark: [None; 3],
            copy: [None; 8],
            deeds: [None; 2],
            count: 0,
        }
    }

    fn read(mut self, range: core::ops::Range<usize>) -> Result<[Option<Deed>; 2], Wrong> {
        let wrong = |what, at| Err(Wrong::Command(what, at));
        let mut at = range.start;
        while at < range.end {
            let Some(header) = self.commands.word(at) else {
                return wrong("they end too late", at);
            };
            // Bits 29 to 31: values for methods in a row. 16 to 28: how many.
            // 13 to 15: subchannel. 0 to 11: method, in words.
            let count = (header >> 16) as usize % 8192;
            let subchannel = header >> 13 & 7;
            let method = header % 4096 * 4;
            if header >> 29 != 1 || header >> 12 & 1 != 0 || count == 0 {
                return wrong("a header of another kind", at);
            }
            let values = (at + 4..).step_by(4).take(count);
            at += 4 + count * 4;
            if at > range.end {
                return wrong("a command that is cut off", at);
            }
            for (method, place) in (method..).step_by(4).zip(values) {
                let Some(value) = self.commands.word(place) else {
                    return wrong("they end too late", place);
                };
                self.take(subchannel, method, value)
                    .map_err(|what| Wrong::Command(what, place))?;
            }
        }
        Ok(self.deeds)
    }

    fn done(&mut self, deed: Deed) -> Result<(), &'static str> {
        let free = self.deeds.get_mut(self.count);
        *free.ok_or("they do too much")? = Some(deed);
        self.count += 1;
        Ok(())
    }

    fn take(&mut self, subchannel: u32, method: u32, value: u32) -> Result<(), &'static str> {
        let number = method as usize / 4;
        match (subchannel, method) {
            (0, 92..=104) => self.host[number - 23] = Some(value),
            (0, 108) => return self.release(value),
            (4, 0) if value == 51_125 => self.is_copy_engine = true,
            (4, _) if !self.is_copy_engine => return Err("another class than the copy engine's"),
            (4, 576..=584) => self.own_mark[number - 144] = Some(value),
            (4, 768) => return self.launch(value),
            (4, 1024..=1052) => self.copy[number - 256] = Some(value),
            _ => return Err("a method that we do not know"),
        }
        Ok(())
    }

    /// The host writes its number: 1 at once, with bit 20 when the engine is
    /// idle.
    fn release(&mut self, value: u32) -> Result<(), &'static str> {
        let idle = match value {
            1 => false,
            1_048_577 => true,
            _ => return Err("another use of the host's semaphore"),
        };
        let [Some(low), Some(high), Some(number), Some(0)] = self.host else {
            return Err("a mark without its place or number");
        };
        self.done(Deed::Mark {
            place: long(high, low),
            number,
            idle,
            by_engine: false,
        })
    }

    fn launch(&mut self, value: u32) -> Result<(), &'static str> {
        if value & (4096 + 8192) != 0 {
            return Err("a copy with addresses in memory");
        }
        let own = match value {
            389 => false,
            398 => true,
            _ => return Err("another launch word"),
        };
        let all = self
            .copy
            .map(|value| value.ok_or("a copy with parts unset"));
        let [a, b, c, d, line_in, line_out, bytes, lines] = all;
        let (line_in, line_out, bytes) = (line_in?, line_out?, bytes?);
        if lines? != 1 || line_in != bytes || line_out != bytes {
            return Err("a copy of more than one line");
        }
        self.done(Deed::Copy {
            source: long(a?, b?),
            target: long(c?, d?),
            bytes: bytes.into(),
        })?;
        match (own, self.own_mark) {
            (false, [None, None, None]) => Ok(()),
            (true, [Some(high), Some(low), Some(number)]) => self.done(Deed::Mark {
                place: long(high, low),
                number,
                idle: true,
                by_engine: true,
            }),
            _ => Err("a launch word that does not fit the engine's own mark"),
        }
    }
}
