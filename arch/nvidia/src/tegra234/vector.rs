// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The memory and the numbers of step 8: what our first two kernels get, and
//! what they must give. Nothing here needs the board; the launches are in
//! `vector_run.rs`.
//!
//! **All results are compared, bit for bit.** Before each launch its place in
//! memory holds the complement of what must come, so neither "nothing was
//! written" nor the result of an earlier launch can look right.
//!
//! **Everything else must stay as it is:** what the kernels only read, and all
//! memory around each result.

use alloc::boxed::Box;
use core::fmt;
use core::ops::Range;

use super::channel::{Contents, What};
use super::context_walk::{CheckedChannel, Work};
use super::image::{Image, Kind};
use super::launch::{self, Argument, Asked, Loaded};
use super::launch_walk::{self, Around, Change, CheckedLaunch, Idle, Notes};
use super::page_tables::{Rights, Tables};
use super::region::{Ours, Piece, Region, View, PAGE};
use super::regs;

/// One number for each thread.
pub(super) const NUMBERS: usize = 1024;
const BLOCKS: [u32; 3] = [4, 1, 1];
const THREADS: [u32; 3] = [256, 1, 1];
const RESULT_BYTES: usize = NUMBERS * 4;

/// The launches of the second and of the third part. The first has one.
pub(super) const MANY: usize = 100;
pub(super) const LAUNCHES: usize = 1 + 2 * MANY;

/// Where the two inputs begin. The first is longer: each launch of the second
/// part begins one number later in it.
const A_AT: usize = 4 * PAGE as usize;
const B_AT: usize = 8 * PAGE as usize;
const NUMBERS_OF_A: usize = NUMBERS + MANY;

/// The places for results, one after the other: a page before, four pages with
/// the result at their beginning, and a page behind.
const PLACES: usize = 8;
const PLACE_BYTES: usize = 6 * PAGE as usize;
const RESULT_AT: usize = PAGE as usize;

const ADD: &str = "vector_add";
const LAST: &str = "write_last";
pub(super) const PROGRAMS: [&str; 2] = [ADD, LAST];
/// The marks: this and the number of the launch, from 1 on.
const MARK: u32 = regs::LAUNCH_MARKS;

/// What `write_last` does in one round: times the first, plus the second.
const FACTOR: u32 = regs::LAST_FACTOR;
const ADDEND: u32 = 1;

/// How long a launch of `write_last` shall take, in microseconds.
const WANTED_US: u64 = 20_000;
pub(super) const FIRST_ROUNDS: u32 = 1000;
/// About 100 ms at 306 MHz: by the wait counts in the code of our image, 8
/// rounds take 22 cycles. Calculated, not measured.
const MOST_ROUNDS: u64 = 11_000_000;

/// What is wrong with a launch or its memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrong {
    /// Its descriptor, bank, commands or place, before it or after.
    Memory(launch_walk::Wrong),
    /// It cannot be made.
    Asked(&'static str),
    /// Milliseconds, and how many entries the channel has read.
    NoMark(u64, u32),
    LateMark(u64),
    WrongMark(u32, u32),
    /// The mark is there, and every result is still what the CPU had put there.
    Nothing,
    /// How many results are wrong; the first of them, what is there, and what
    /// must be.
    Results(usize, usize, u32, u32),
    /// Step 9: how many results are too far off, how many there are, and which
    /// is the first; what is there, and what the CPU has.
    Rows([usize; 3], u32, u32),
    /// Step 10: how many rows still have what the CPU had put there, how many
    /// there are, and the first of them.
    Unwritten([usize; 3]),
    /// The first row whose result is infinite or no number, and its bits.
    NoNumber(usize, u32),
    /// Only a second look has found all of them right: the first one that was
    /// not there before.
    TooEarly(usize),
    /// The second look found one that was right before.
    ChangedLater(usize),
    /// Which memory, and the first wrong byte.
    Changed(&'static str, usize),
}

impl From<launch_walk::Wrong> for Wrong {
    fn from(why: launch_walk::Wrong) -> Self {
        Self::Memory(why)
    }
}

impl fmt::Display for Wrong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Memory(why) => write!(f, "{why}"),
            Self::Asked(why) => write!(f, "it cannot be made: {why}"),
            Self::NoMark(limit, get) => write!(
                f,
                "its mark did not come in {limit} ms. The channel's page says it has read {get} \
                 entries of its ring"
            ),
            Self::LateMark(took) => write!(f, "its mark came too late, after {took} us"),
            Self::WrongMark(value, wanted) => {
                write!(f, "its mark is {value:#010x}, wanted {wanted:#010x}")
            }
            Self::Nothing => f.write_str(
                "its mark is there, and no result. The kernel ran, or not, and wrote nothing",
            ),
            Self::Results(count, first, found, wanted) => write!(
                f,
                "{count} of {NUMBERS} results are wrong, first number {first}: {found:#010x}, \
                 wanted {wanted:#010x}"
            ),
            Self::Rows([count, all, first], found, wanted) => write!(
                f,
                "{count} of {all} results are too far off, first row {first}: {found:#010x}, the \
                 CPU has {wanted:#010x}"
            ),
            Self::Unwritten([count, all, first]) => write!(
                f,
                "its mark is there, but {count} of {all} rows have no result, first row {first}"
            ),
            Self::NoNumber(row, found) => write!(
                f,
                "the result of row {row} is infinite or no number: {found:#010x}"
            ),
            Self::TooEarly(first) => write!(
                f,
                "the kernel ended after its report: at the first look number {first} was not \
                 there, a moment later all are right"
            ),
            Self::ChangedLater(first) => write!(
                f,
                "its results were right at first and are not any more, first number {first}. \
                 Something wrote after its report"
            ),
            Self::Changed(what, at) => write!(f, "{what} changed, first at byte {at:#x}"),
        }
    }
}

/// What one launch does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Task {
    /// `vector_add`, from this number of the first input on.
    Add { from: usize },
    /// `write_last` with so many rounds.
    Last { rounds: u32 },
}

impl Task {
    pub const fn program(self) -> &'static str {
        match self {
            Self::Add { .. } => ADD,
            Self::Last { .. } => LAST,
        }
    }
}

/// The fastest launch of `write_last` so far: its rounds, and its microseconds
/// from before the doorbell to the look that found its mark.
///
/// That time also has all that is not the kernel's: the time between two looks,
/// or a line on serial. So the kernel is never slower than this says, and a
/// launch made by it takes [`WANTED_US`] at most. It is too short at first, and
/// each launch corrects that for the next.
#[derive(Debug, Clone, Copy)]
pub(super) struct Pace {
    rounds: u32,
    took: u64,
}

impl Pace {
    pub fn of(rounds: u32, took: u64) -> Self {
        let took = took.max(1);
        Self { rounds, took }
    }

    pub fn learn(&mut self, rounds: u32, took: u64) {
        let new = Self::of(rounds, took);
        let speed = |one: &Self, other: &Self| u64::from(one.rounds).saturating_mul(other.took);
        if speed(&new, self) > speed(self, &new) {
            *self = new;
        }
    }

    /// The rounds of the next launch.
    pub fn next(&self) -> u32 {
        let rounds = u64::from(self.rounds) * WANTED_US / self.took;
        rounds.clamp(1, MOST_ROUNDS) as u32
    }
}

/// All results of a launch. Each is read once, so that what is told is what was
/// judged, also of one that comes at this moment.
pub(super) fn judge(found: impl Fn(usize) -> u32, right: Right) -> Result<(), Wrong> {
    let (mut count, mut first, mut nothing) = (0, None, true);
    for at in 0..NUMBERS {
        let (now, wanted) = (found(at), right.number(at));
        // Before the launch the opposite of the right one lies there.
        nothing &= now == !wanted;
        if now != wanted {
            count += 1;
            first = first.or(Some((at, now, wanted)));
        }
    }
    match first {
        None => Ok(()),
        Some(_) if nothing => Err(Wrong::Nothing),
        Some((at, now, wanted)) => Err(Wrong::Results(count, at, now, wanted)),
    }
}

/// What a kernel must give, worked out by the CPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Right {
    Sums {
        from: usize,
    },
    /// Of thread i: i times the first, plus the second.
    Line {
        factor: u32,
        addend: u32,
    },
}

impl Right {
    pub fn of(task: Task) -> Self {
        let rounds = match task {
            Task::Add { from } => return Self::Sums { from },
            Task::Last { rounds } => rounds,
        };
        // So many rounds are again a factor and an addend: by squaring.
        let then = |(a, b): (u32, u32), (c, d): (u32, u32)| {
            (a.wrapping_mul(c), b.wrapping_mul(c).wrapping_add(d))
        };
        let (mut all, mut power, mut left) = ((1, 0), (FACTOR, ADDEND), rounds);
        while left > 0 {
            if left & 1 == 1 {
                all = then(all, power);
            }
            power = then(power, power);
            left >>= 1;
        }
        let (factor, addend) = all;
        Self::Line { factor, addend }
    }

    /// The bits of one result.
    pub fn number(self, at: usize) -> u32 {
        match self {
            Self::Sums { from } => (a(from + at) + b(at)).to_bits(),
            Self::Line { factor, addend } => (at as u32).wrapping_mul(factor).wrapping_add(addend),
        }
    }
}

/// A number of either sign from 1/256 to 256, with all bits of its fraction in
/// use. So sums are rounded, and none is below the smallest normal number.
fn input(seed: u32) -> f32 {
    let mut bits = seed.wrapping_mul(FACTOR);
    bits = (bits ^ bits >> 15).wrapping_mul(FACTOR);
    bits = (bits ^ bits >> 13).wrapping_mul(FACTOR);
    bits ^= bits >> 16;
    let exponent = 127 - 8 + (bits >> 23 & 15);
    let fraction = bits & ((1 << 23) - 1);
    f32::from_bits(bits & 1 << 31 | exponent << 23 | fraction)
}

pub(super) fn a(at: usize) -> f32 {
    input(at as u32 * 2 + 1)
}

pub(super) fn b(at: usize) -> f32 {
    input(at as u32 * 2 + 2)
}

/// Whether an image has the two kernels of step 8, as we know them. Before
/// anything is changed: an image without them would end the step in its middle.
pub fn check_kernels(image: &Image<'_>) -> Result<(), &'static str> {
    const ADDS: &[Kind] = &[Kind::Address, Kind::Address, Kind::Address, Kind::Number];
    const LASTS: &[Kind] = &[Kind::Address, Kind::Number];
    let mut bytes = 0;
    for (name, parameters) in PROGRAMS.into_iter().zip([ADDS, LASTS]) {
        let kernel = image.kernel(name);
        let kernel = kernel.ok_or("there is no vector_add or no write_last in it")?;
        if !kernel.parameters().eq(parameters.iter().copied()) {
            return Err("vector_add or write_last has other parameters");
        }
        if kernel.shared() != 0 || kernel.barriers() != 0 {
            return Err("vector_add or write_last has shared memory or barriers");
        }
        bytes += kernel.code().len().next_multiple_of(regs::PROGRAM_ALIGN);
    }
    if bytes as u64 > regs::CODE_PAGES * PAGE {
        return Err("vector_add and write_last are too long");
    }
    Ok(())
}

/// The memory of step 8, in the channel's tables from the start, and how far
/// it is used.
pub(super) struct Vector {
    /// Until the channel's memory was checked.
    loaded: Option<Loaded<'static>>,
    /// None also while a launch runs, and after one that has failed.
    idle: Option<Idle<'static>>,
    inputs: Piece,
    results: Piece,
    contents: Contents,
    /// The first ones are its own, then those of step 9.
    shown: [Work; 9],
    works: usize,
    /// What was asked for last at each place.
    places: [Option<Right>; PLACES],
    begun: usize,
    /// Launches of step 9, in the same memory for launches.
    others: usize,
}

/// Blocks of threads, and threads of a block.
#[derive(Debug, Clone, Copy)]
pub(super) struct Grid {
    pub blocks: [u32; 3],
    pub threads: [u32; 3],
}

/// The launch that a doorbell may start.
pub(super) struct Ready {
    pub launch: CheckedLaunch<'static>,
    pub right: Right,
    place: usize,
}

/// Bytes of the results' piece.
const fn result_of(place: usize) -> Range<usize> {
    let start = place * PLACE_BYTES + RESULT_AT;
    start..start + RESULT_BYTES
}

fn pattern(piece: &mut Piece, contents: Contents) {
    for (number, bytes) in piece.bytes().chunks_exact_mut(8).enumerate() {
        bytes.copy_from_slice(&contents.long(What::Bands, number * 8).to_le_bytes());
    }
}

impl Vector {
    /// Take the memory, fill it, and show it to the channel, whose tables
    /// nobody has checked yet. `names`: the kernels that are put there.
    #[inline(never)]
    pub fn make(
        region: &mut Region,
        tables: &mut Tables,
        contents: Contents,
        image: &Image<'static>,
        names: &[&str],
    ) -> Result<Box<Self>, &'static str> {
        const NONE: &str = "there is no memory left";
        let pieces = launch::Pieces::take(region).ok_or(NONE)?;
        let mut take = |pages| region.take(pages * PAGE, PAGE).ok_or(NONE);
        let (mut inputs, mut results) = (take(regs::INPUT_PAGES)?, take(regs::RESULT_PAGES)?);
        pieces.map(tables)?;
        tables.map(&inputs, regs::INPUTS_PLACE, Rights::READ)?;
        tables.map(&results, regs::RESULTS_PLACE, Rights::READ_WRITE)?;
        let work = |(memory, place, write)| Work {
            memory,
            place,
            write,
        };
        let [code, banks, descriptors] = pieces.shown().map(work);
        let shown = [
            code,
            banks,
            descriptors,
            work((inputs.memory(), regs::INPUTS_PLACE, false)),
            work((results.memory(), regs::RESULTS_PLACE, true)),
            code,
            code,
            code,
            code,
        ];
        pattern(&mut inputs, contents);
        pattern(&mut results, contents);
        for (start, count, number) in [
            (A_AT, NUMBERS_OF_A, a as fn(usize) -> f32),
            (B_AT, NUMBERS, b),
        ] {
            let bytes = &mut inputs.bytes()[start..start + count * 4];
            for (at, bytes) in bytes.chunks_exact_mut(4).enumerate() {
                bytes.copy_from_slice(&number(at).to_le_bytes());
            }
        }
        Ok(Box::new(Self {
            loaded: Some(pieces.load(image, names, contents)?),
            idle: None,
            inputs,
            results,
            contents,
            shown,
            works: 5,
            places: [None; PLACES],
            begun: 0,
            others: 0,
        }))
    }

    /// For the check of the channel's tables.
    pub fn shown(&self) -> &[Work] {
        &self.shown[..self.works]
    }

    /// The channel's tables show this, too: the memory of step 9.
    pub fn show_too(&mut self, more: impl Iterator<Item = Work>) {
        for (free, work) in self.shown[5..].iter_mut().zip(more) {
            *free = work;
            self.works += 1;
        }
    }

    /// Launches for which something was written, those of step 9 included.
    pub const fn begun(&self) -> usize {
        self.begun + self.others
    }

    /// Look at it where it lies, before the GPU knows the channel.
    pub fn check(
        &mut self,
        channel: &mut CheckedChannel,
        mut clean: impl FnMut(Ours),
    ) -> Result<(), Wrong> {
        let loaded = self.loaded.take().ok_or(Wrong::Asked("no kernels"))?;
        let tables = channel.around(&[]).tables;
        self.idle = Some(Idle::check(loaded, tables, &mut clean)?);
        self.look_at_data(true, clean)
    }

    /// Get everything ready for the next launch, and look at it.
    pub fn prepare(
        &mut self,
        task: Task,
        channel: &mut CheckedChannel,
        mut clean: impl FnMut(Ours),
    ) -> Result<Ready, Wrong> {
        const RUNS: Wrong = Wrong::Asked("the last one has not ended");
        let idle = self.idle.take().ok_or(RUNS)?;
        let program = idle.program(task.program());
        let program = program.ok_or(Wrong::Asked("no such kernel"))?;
        let place = self.begun % PLACES;
        let right = Right::of(task);
        let bytes = result_of(place);
        for (at, number) in bytes.clone().step_by(4).zip(0..) {
            let put = self.results.put(at, !right.number(number));
            put.ok_or(Wrong::Asked("no place for its results"))?;
        }
        clean(self.result(place)?);
        self.places[place] = Some(right);
        self.begun += 1;

        let input = |at: usize| Argument::Input {
            place: regs::INPUTS_PLACE + at as u64,
            bytes: RESULT_BYTES as u64,
        };
        let output = Argument::Output {
            place: regs::RESULTS_PLACE + bytes.start as u64,
            bytes: RESULT_BYTES as u64,
        };
        let (adds, lasts);
        let arguments: &[Argument] = match task {
            Task::Add { from } => {
                let count = Argument::Number(NUMBERS as u32);
                adds = [input(A_AT + from * 4), input(B_AT), output, count];
                &adds
            }
            Task::Last { rounds } => {
                lasts = [output, Argument::Number(rounds)];
                &lasts
            }
        };
        let asked = Asked {
            program,
            blocks: BLOCKS,
            threads: THREADS,
            arguments,
            number: number(self.begun() - 1),
        };
        let data = [&self.inputs, &self.results];
        let around = channel.around(&data);
        let launch = idle.prepare(&asked, around, clean)?;
        Ok(Ready {
            launch,
            right,
            place,
        })
    }

    /// The same for a launch of step 9, whose data is not here.
    pub fn prepare_other(
        &mut self,
        name: &str,
        grid: Grid,
        arguments: &[Argument],
        around: Around<'_>,
        clean: impl FnMut(Ours),
    ) -> Result<CheckedLaunch<'static>, Wrong> {
        const RUNS: Wrong = Wrong::Asked("the last one has not ended");
        let idle = self.idle.take().ok_or(RUNS)?;
        let program = idle.program(name).ok_or(Wrong::Asked("no such kernel"))?;
        self.others += 1;
        let asked = Asked {
            program,
            blocks: grid.blocks,
            threads: grid.threads,
            arguments,
            number: number(self.begun() - 1),
        };
        Ok(idle.prepare(&asked, around, clean)?)
    }

    /// The launch has ended, and its memory is for the next one.
    pub fn ended(&mut self, idle: Idle<'static>) {
        self.idle = Some(idle);
    }

    /// The memory of the results at a place.
    pub fn result(&self, place: usize) -> Result<Ours, Wrong> {
        let part = self.results.part(result_of(place).start, RESULT_BYTES);
        part.ok_or(Wrong::Asked("no place for its results"))
    }

    /// The first result that is not right. Clean and invalidate before.
    pub fn compare(&self, (place, right): (usize, Right)) -> Result<(), Wrong> {
        let view = self.results.view();
        let start = result_of(place).start;
        judge(|at| view.word(start + at * 4).unwrap_or(0), right)
    }

    /// The memory before and behind a result, up to those of the next places.
    pub fn look_beside(
        &self,
        (place, _): (usize, Right),
        mut clean: impl FnMut(Ours),
    ) -> Result<(), Wrong> {
        let all = place * PLACE_BYTES..(place + 1) * PLACE_BYTES;
        let part = self.results.part(all.start, PLACE_BYTES);
        clean(part.ok_or(Wrong::Asked("no place for its results"))?);
        let result = result_of(place);
        self.is_pattern(&self.results.view(), all.start..result.start)?;
        self.is_pattern(&self.results.view(), result.end..all.end)
    }

    fn is_pattern(&self, results: &View<'_>, range: Range<usize>) -> Result<(), Wrong> {
        match self.contents.difference(results, What::Bands, range) {
            Some(at) => Err(Wrong::Changed("the memory beside the results", at)),
            None => Ok(()),
        }
    }

    /// What the kernels read, and all results with everything between them.
    /// `with_last`: also the last result, which after a failure is what it is.
    pub fn look_at_data(&self, with_last: bool, mut clean: impl FnMut(Ours)) -> Result<(), Wrong> {
        clean(self.inputs.memory());
        let view = self.inputs.view();
        let changed = |at| Err(Wrong::Changed("what the kernels read has", at));
        let (a_end, b_end) = (A_AT + NUMBERS_OF_A * 4, B_AT + RESULT_BYTES);
        for band in [0..A_AT, a_end..B_AT, b_end..view.length()] {
            if let Some(at) = self.contents.difference(&view, What::Bands, band) {
                return changed(at);
            }
        }
        let all_a = (0..NUMBERS_OF_A).map(|i| (A_AT + i * 4, a(i)));
        let all_b = (0..NUMBERS).map(|i| (B_AT + i * 4, b(i)));
        for (at, number) in all_a.chain(all_b) {
            if view.word(at) != Some(number.to_bits()) {
                return changed(at);
            }
        }
        clean(self.results.memory());
        let view = self.results.view();
        let last = self.begun.checked_sub(1).map(|last| last % PLACES);
        let mut free = 0;
        for (place, right) in self.places.iter().enumerate() {
            let result = result_of(place);
            self.is_pattern(&view, free..result.start)?;
            free = result.end;
            match right {
                Some(_) if !with_last && last == Some(place) => {}
                Some(right) => {
                    let numbers = result.step_by(4).enumerate();
                    let mut wrong =
                        numbers.filter(|(at, byte)| view.word(*byte) != Some(right.number(*at)));
                    if let Some((_, byte)) = wrong.next() {
                        return Err(Wrong::Changed("a result has", byte));
                    }
                }
                None => self.is_pattern(&view, result)?,
            }
        }
        self.is_pattern(&view, free..view.length())
    }

    /// Everything between two launches: code, banks, descriptors, data.
    pub fn look(
        &self,
        channel: &mut CheckedChannel,
        mut clean: impl FnMut(Ours),
    ) -> Result<Notes, Wrong> {
        const RUNS: Wrong = Wrong::Asked("the last one has not ended");
        let idle = self.idle.as_ref().ok_or(RUNS)?;
        let around = channel.around(&[]);
        let notes = idle.look(around.tables, &mut clean)?;
        idle.look_at_ring(around.ring, &mut clean)?;
        self.look_at_data(true, clean)?;
        Ok(notes)
    }

    /// The first launch that has this word of its descriptor changed.
    pub fn changed_word(&self, word: usize) -> Option<Change> {
        self.idle.as_ref()?.changed_word(word)
    }

    /// For the report: the place of the last result for the GPU, its first four
    /// words, and what they must be.
    pub fn last(&self, mut clean: impl FnMut(Ours)) -> Option<Last> {
        let place = self.begun.checked_sub(1)? % PLACES;
        let right = self.places[place]?;
        clean(self.result(place).ok()?);
        let start = result_of(place).start;
        let view = self.results.view();
        let words = [0, 1, 2, 3].map(|at| view.word(start + at * 4).unwrap_or(0));
        let wanted = [0, 1, 2, 3].map(|at| right.number(at));
        Some((regs::RESULTS_PLACE + start as u64, words, Some(wanted)))
    }
}

impl Ready {
    /// What [`Vector::compare`] needs, also after the launch is gone.
    pub const fn result(&self) -> (usize, Right) {
        (self.place, self.right)
    }
}

/// Where the last result is for the GPU, its first four words, and what they
/// must be, if somebody still knows.
pub(super) type Last = (u64, [u32; 4], Option<[u32; 4]>);

/// The mark that this launch must leave, counted from 0.
pub(super) const fn number(launch: usize) -> u32 {
    MARK + 1 + launch as u32
}

/// The numbers of the bits that are set.
pub(super) struct Bits(pub u64);

impl fmt::Display for Bits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut bits = (0..64).filter(|bit| self.0 >> bit & 1 == 1);
        if let Some(first) = bits.next() {
            write!(f, "{first}")?;
        }
        bits.try_for_each(|bit| write!(f, ", {bit}"))
    }
}

/// What the low 16 bits of an SM's warp error say, by `hw_gr_ga10b.h` (see
/// `sources.md`).
pub(super) const fn warp_error(value: u32) -> &'static str {
    match value & regs::WARP_ERROR_MASK {
        0 => "no error of a warp",
        regs::WARP_STACK => "an error of the stack",
        regs::WARP_COUNTER_ODD => "the program counter is no place of an instruction",
        regs::WARP_COUNTER_FAR => "the program counter went too far",
        regs::WARP_PAIR => "registers that do not fit together",
        regs::WARP_INSTRUCTION => "an instruction that it does not know or may not run",
        regs::WARP_PARAMETER => "a wrong parameter of an instruction",
        regs::WARP_REGISTER => "a register that the kernel does not have",
        regs::WARP_ADDRESS => "an address out of range",
        regs::WARP_ADDRESS_ODD => "an address that is not a multiple of its size",
        regs::WARP_SPACE => "a wrong address space",
        regs::WARP_BANK => "an address beyond a constant bank",
        regs::WARP_MEMORY_FAULT => "a memory fault",
        regs::WARP_FORMAT => "a wrong format of a texture",
        regs::WARP_LAYOUT => "a wrong layout of a texture",
        regs::WARP_REFUSED => "refused by the memory unit",
        _ => "an error that we do not know",
    }
}
