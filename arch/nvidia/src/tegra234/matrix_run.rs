// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step 9: matrix products, on the channel of step 7 and after the launches of
//! step 8. The same launches as there, with another kernel and more memory.
//!
//! 1. The smallest shape once, then a look at all memory.
//! 2. Each other shape once, and the smallest again.
//! 3. Each shape five times, the vectors in turn.
//! 4. The largest shape ten times.
//!
//! That is case 1. **Case 2** goes on for a minute with the launches of one
//! Granite token after the other, in their order and sizes. Before each launch
//! the CPU writes its vector to a place that was used before, and the places of
//! launches and the ring go round. **Case 3** has only the first launch of
//! case 1, and then reads every byte of the window in high memory once.
//!
//! **What decides** is in `matrix.rs`: how far each result may be off. That is
//! arithmetic and no guess about this chip. Speed, the memory's rate, and
//! whether the bits are the CPU's are told and never judged.
//!
//! The CPU works out its answers before the first launch, so it never competes
//! with the GPU for memory while a time is taken. For case 3 it does so between
//! the launches.

use super::access::Submitted;
use super::channel_run::NO_MEMORY;
use super::compute::Step;
use super::context_report::Reached;
use super::finish::finish;
use super::launch::{entry_of, place_of};
use super::launch_times::Lap;
use super::launch_walk::CheckedLaunch;
use super::matrix::{Case, Detail, Shape, Source, Task, COPIES};
use super::matrix::{EACH, LARGEST, PRODUCTS, SHAPES, VECTORS};
use super::programs::check_clocks;
use super::region;
use super::steps::{check_guards, Board, Failure};
use super::vector::{Wrong, LAUNCHES};
use super::vector_run::{first_and_second, OnTheWindow, Times};

/// The limits of the three cases. The minute itself is in the second one: on
/// the board it began within a second of the case (2027-01-01).
const PRODUCTS_MS: u64 = 20_000;
const MINUTE_MS: u64 = 90_000;
const WINDOW_MS: u64 = 30_000;
/// For a stage that raises a rate between case 1 and step 10: 10 s of launches
/// before the one step of the memory, 10 s after it, and its requests.
#[cfg(feature = "orin-rates")]
const STAGE_MS: u64 = 40_000;
/// A launch takes from 80 us to some milliseconds, and its time shall say how
/// fast the memory is.
const ROUND_US: u64 = 20;

/// The matrix products of one token of Granite: in each of its layers queries,
/// keys, values, the way out of the attention, into and out of the MLP; then
/// the head in 16 parts. All of them read 704,643,072 bytes, as Granite does.
const LAYERS: usize = 28;
const OF_LAYER: [usize; 6] = [1, 0, 0, 1, 2, 3];
const HEAD: usize = 4;
const HEAD_PARTS: usize = 16;
pub(super) const ROUND: usize = LAYERS * OF_LAYER.len() + HEAD_PARTS;
/// The minute ends here, however fast the launches are: 32 bits of a launch's
/// number are far from used up. It is meant to end by the clock. On the board a
/// launch took 385 us in the mean with the memory at 2133 MHz (2027-01-01),
/// which is 156,000 in 60 s; this is as many as with 250 us each, and 228 of
/// the 385 are the CPU's. The 120,000 of before ended it after 46 s.
pub(super) const MOST_OF_MINUTE: usize = 240_000;
/// Between two looks at all memory in the minute.
pub(super) const LOOK_EVERY_US: u64 = 5_000_000;

/// Whether the minute ends after `number` launches, `passed` microseconds after
/// it began: not before its time, unless there are too many.
pub(super) const fn minute_is_over(passed: u64, seconds: u64, number: usize) -> bool {
    passed >= seconds * 1_000_000 || number >= MOST_OF_MINUTE
}

/// Which shape launch `number` of a round has.
pub(super) const fn shape_in_round(number: usize) -> usize {
    if number < LAYERS * OF_LAYER.len() {
        OF_LAYER[number % OF_LAYER.len()]
    } else {
        HEAD
    }
}

/// Launch `number` of the minute. Its place for the vector had another vector
/// the last time, so a GPU that sees old memory gives another result.
pub(super) const fn task_of_minute(number: usize) -> Task {
    let copy = number % COPIES;
    Task {
        from: Source::Region(shape_in_round(number % ROUND)),
        vector: (copy + number / COPIES) % VECTORS,
        copy: Some(copy),
    }
}

/// What is told of all products at the end.
#[derive(Debug, Clone, Copy)]
pub(super) struct Products {
    right: usize,
    /// Those of which every bit is the CPU's.
    equal: usize,
    /// The longest time between two looks after the PMU while the numbers were
    /// made, in microseconds.
    longest: u64,
}

impl Products {
    pub const NONE: Self = Self {
        right: 0,
        equal: 0,
        longest: 0,
    };
}

/// Hundredths of 1 GB/s. Bytes in a microsecond are millions in a second.
pub(super) const fn speed(bytes: u64, microseconds: u64) -> u64 {
    let time = if microseconds == 0 { 1 } else { microseconds };
    bytes / 10 / time
}

/// The times of each shape in a part.
type OfShapes = [Times; SHAPES.len()];

/// What is told of the minute: all of it, and since the last look.
#[derive(Debug, Clone, Copy)]
struct Minute {
    /// The kernels of each whole round, and everything of a round but the looks
    /// at all memory.
    kernels: Times,
    rounds: Times,
    /// The kernels of all launches.
    all_kernels: u64,
    /// What a launch takes beside its kernel.
    beside: Times,
    /// Bytes of weights.
    bytes: u64,
}

/// Everything of one launch, in microseconds: its kernel, and the rest.
struct Took {
    kernel: u64,
    beside: u64,
}

impl<B: Board> Step<'_, '_, B> {
    /// Step 8 has passed as far as it can while its channel stays.
    #[inline(never)]
    pub(super) fn begin_step_9(&mut self) -> Result<(), Failure> {
        self.marks_are_there()?;
        self.kernels_have_run();
        check_guards(self.going.board)?;
        self.going.tell(format_args!(
            "GPU step 8 of {} done. Its channel stays for step 9 and is taken off after it",
            self.own.limit
        ));
        self.own.number = 9;
        self.reached = Reached::Numbers;
        let matrix = self.own.matrix.as_ref().ok_or(NO_MEMORY)?;
        let (tiles, tile) = (matrix.tiles(), matrix.tile());
        let seconds = self.going.board.matrix_seconds();
        self.going.renew(match self.own.case {
            Case::Products => PRODUCTS_MS,
            Case::Minute => MINUTE_MS,
            Case::Window => WINDOW_MS,
        });
        match self.own.case {
            Case::Products => self.going.tell(format_args!(
                "GPU step 9: matrix products, {PRODUCTS} launches, one at a time. Any failure \
                 switches the board off"
            )),
            Case::Minute => self.going.tell(format_args!(
                "GPU step 9: case 2, matrix products, {PRODUCTS} launches, then for {} s the \
                 {ROUND} launches of one Granite token over and over, one at a time. Any failure \
                 switches the board off",
                seconds
            )),
            Case::Window => self.going.tell(format_args!(
                "GPU step 9: case 3, matrix products with weights in high memory, 1 launch and \
                 then {tiles} of {tile}, one at a time. Any failure switches the board off"
            )),
        }
        self.make_numbers()
    }

    /// Look after the PMU, and remember how long nobody did.
    fn serve_soon(&mut self, last: &mut u64) -> Result<(), Failure> {
        self.serve()?;
        let took = self.going.since(*last);
        self.own.products.longest = self.own.products.longest.max(took);
        *last = self.going.board.now();
        self.going.check()
    }

    /// Fill the memory, and work out what must come.
    #[inline(never)]
    fn make_numbers(&mut self) -> Result<(), Failure> {
        let start = self.going.board.now();
        let mut last = start;
        let used = self.going.board.region().ok_or(Failure::NoMemory)?;
        let free = region::SIZE - (used.rest().start() - used.base());
        let parts = self.own.matrix.as_ref().ok_or(NO_MEMORY)?.parts();
        for part in parts {
            let matrix = self.own.matrix.as_mut().ok_or(NO_MEMORY)?;
            let board = &mut *self.going.board;
            let filled = matrix.fill(part, |piece| board.clean_and_invalidate(piece));
            filled.map_err(|why| self.wrong(why))?;
            self.serve_soon(&mut last)?;
        }
        let matrix = self.own.matrix.as_mut().ok_or(NO_MEMORY)?;
        let board = &mut *self.going.board;
        matrix.fill_rest(|piece| board.clean_and_invalidate(piece));
        self.serve_soon(&mut last)?;
        let filled = self.going.since(start);
        loop {
            let matrix = self.own.matrix.as_mut().ok_or(NO_MEMORY)?;
            let is_more = matrix.work_out();
            self.serve_soon(&mut last)?;
            if !is_more.map_err(|why| self.wrong(Wrong::Asked(why)))? {
                break;
            }
        }
        let all = self.going.since(start);
        let longest = self.own.products.longest;
        self.going.tell(format_args!(
            "made-up weights and {VECTORS} vectors: written in {filled} us, and the CPU's \
             answers in {} us. At most {longest} us between two looks after the PMU",
            all - filled
        ));
        self.going.tell(format_args!(
            "{} KiB of the GPU's memory are free",
            free >> 10
        ));
        self.look_at_matrix()?;
        self.serve()?;
        check_clocks(self.going)
    }

    /// All launches, with everything that is looked at between them.
    #[inline(never)]
    pub(super) fn run_products(&mut self, submitted: &Submitted) -> Result<(), Failure> {
        self.reached = Reached::FirstProduct;
        let shape = self.shape(0)?;
        let all = self.own.matrix.as_ref().ok_or(NO_MEMORY)?.planned();
        self.going.next(format_args!(
            "ring the doorbell for product 1 of {all}: a matrix of {shape} and a vector"
        ))?;
        self.part(submitted, "the first product", 0, |_| 0, 1)?;
        if self.own.case == Case::Window {
            return self.run_window(submitted);
        }
        self.run_shapes(submitted)?;
        if self.own.case == Case::Minute {
            self.run_minute(submitted)?;
        }
        #[cfg(feature = "orin-rates")]
        if self.own.case == Case::Products && self.own.model.is_some() {
            self.run_for_stage(submitted)?;
        }
        Ok(())
    }

    /// The steady load of a stage that raises a rate: the launches of case 2,
    /// for as long as the stage wants them. None without such a stage. What it
    /// raised stays for step 10.
    #[cfg(feature = "orin-rates")]
    #[inline(never)]
    fn run_for_stage(&mut self, submitted: &Submitted) -> Result<(), Failure> {
        let mut times = Times::NONE;
        let mut number = 0;
        let mut failure = None;
        B::raise_with(&mut || {
            const FAILED: &str = "a launch of the GPU has failed";
            if failure.is_some() {
                return Err(FAILED);
            }
            // Only with the first launch: a boot without a stage keeps its time.
            if number == 0 {
                self.reached = Reached::Minute;
                self.going.renew(STAGE_MS);
            }
            match self.timed_product(submitted, task_of_minute(number)) {
                Ok(took) => {
                    times.add(took.kernel);
                    number += 1;
                    Ok(())
                }
                Err(why) => {
                    failure = Some(why);
                    Err(FAILED)
                }
            }
        });
        if let Some(why) = failure {
            return Err(why);
        }
        if number == 0 {
            return Ok(());
        }
        // A stage that went back has closed the gate for work: the looks below
        // still run, and the next launch does not.
        self.look_in_minute(&times, number)?;
        self.going.board.may_begin().map_err(Failure::NotAccepted)
    }

    /// The rest of case 1.
    #[inline(never)]
    fn run_shapes(&mut self, submitted: &Submitted) -> Result<(), Failure> {
        self.reached = Reached::Products;
        let count = SHAPES.len();
        self.going
            .next(format_args!("ring the doorbell for each shape once"))?;
        let once = |number: usize| (number + 1) % count;
        self.part(submitted, "each shape once", 1, once, count)?;
        self.going.next(format_args!(
            "ring the doorbell for each shape {EACH} times"
        ))?;
        let turns = |number: usize| number % count;
        let first = 1 + count;
        self.part(submitted, "each shape 5 times", first, turns, EACH * count)?;
        self.going.next(format_args!(
            "ring the doorbell for the largest shape {LARGEST} times"
        ))?;
        let largest = |_| count - 1;
        let first = first + EACH * count;
        self.part(submitted, "the largest shape", first, largest, LARGEST)
    }

    /// The launches of one token after the other, for a minute.
    #[inline(never)]
    fn run_minute(&mut self, submitted: &Submitted) -> Result<(), Failure> {
        self.reached = Reached::Minute;
        let seconds = self.going.board.matrix_seconds();
        self.going.next(format_args!(
            "ring the doorbell for {} s. The CPU writes each vector, and the places of launches \
             and the ring are used again",
            seconds
        ))?;
        let equal = self.own.products.equal;
        let mut minute = Minute {
            kernels: Times::NONE,
            rounds: Times::NONE,
            all_kernels: 0,
            beside: Times::NONE,
            bytes: 0,
        };
        #[cfg(feature = "orin-rates")]
        self.going.board.minute(true);
        let start = self.going.board.now();
        let mut looked = start;
        let mut times = Times::NONE;
        // Of the round that is under way.
        let mut round = [0; 2];
        let mut number = 0;
        loop {
            let task = task_of_minute(number);
            let took = self.timed_product(submitted, task)?;
            times.add(took.kernel);
            minute.all_kernels += took.kernel;
            minute.beside.add(took.beside);
            minute.bytes += self.shape_from(task.from)?.weight_bytes() as u64;
            round[0] += took.kernel;
            round[1] += took.kernel + took.beside;
            number += 1;
            if number % ROUND == 0 {
                minute.kernels.add(round[0]);
                minute.rounds.add(round[1]);
                round = [0; 2];
            }
            let is_last = minute_is_over(self.going.since(start), seconds, number);
            if is_last || self.going.since(looked) >= LOOK_EVERY_US {
                self.look_in_minute(&times, number)?;
                times = Times::NONE;
                looked = self.going.board.now();
            }
            if is_last {
                break;
            }
        }
        let all = self.going.since(start);
        #[cfg(feature = "orin-rates")]
        self.going.board.minute(false);
        // Serial takes 87 us for each character. That line has some 400, and
        // the next ones 250 each: the PMU may wait for one of them, and not
        // for all.
        self.serve()?;
        if all < seconds * 1_000_000 {
            self.going.tell(format_args!(
                "NOTE: {number} launches are the most, and they came before {seconds} s were over"
            ));
        }
        self.tell_minute(&minute, number, all, equal)
    }

    /// Everything that is looked at after a part, and all marks.
    #[inline(never)]
    fn look_in_minute(&mut self, times: &Times, number: usize) -> Result<(), Failure> {
        self.serve()?;
        self.look_at_matrix()?;
        self.marks_are_there()?;
        check_guards(self.going.board)?;
        let begun = self.own.vector.as_ref().map_or(0, |vector| vector.begun());
        self.after_part("the minute", times, begun - times.count as usize)?;
        self.going.tell(format_args!(
            "{number} launches of the minute, whole tokens: {}",
            number / ROUND
        ));
        self.serve()?;
        check_clocks(self.going)
    }

    #[inline(never)]
    fn tell_minute(
        &mut self,
        minute: &Minute,
        number: usize,
        all: u64,
        equal: usize,
    ) -> Result<(), Failure> {
        let equal = self.own.products.equal - equal;
        let Minute {
            kernels,
            rounds,
            all_kernels,
            beside,
            bytes,
        } = minute;
        let rate = speed(*bytes, *all_kernels);
        self.going.tell(format_args!(
            "the minute: {number} launches in {} ms, bits equal to the CPU's in {equal}. The \
             launches took {} us beside their kernels in the mean, {} us at most. The kernels \
             read {}.{:02} GB/s of weights",
            all / 1000,
            beside.mean(),
            beside.most,
            rate / 100,
            rate % 100
        ));
        self.serve()?;
        if rounds.count == 0 {
            self.going
                .tell(format_args!("NOTE: not one whole token in this time"));
            return Ok(());
        }
        self.going.tell(format_args!(
            "the {ROUND} matrix products of a token, {} times: the kernels {} us in the mean, {} \
             at least, {} at most. With everything between them {} us in the mean, {} at most",
            rounds.count,
            kernels.mean(),
            kernels.least,
            kernels.most,
            rounds.mean(),
            rounds.most
        ));
        self.serve()
    }

    /// Every byte of the window once, each tile with one vector.
    #[inline(never)]
    fn run_window(&mut self, submitted: &Submitted) -> Result<(), Failure> {
        self.reached = Reached::Window;
        let matrix = self.own.matrix.as_ref().ok_or(NO_MEMORY)?;
        let (tiles, shape) = (matrix.tiles(), matrix.tile());
        self.going.next(format_args!(
            "ring the doorbell for {tiles} matrices of {shape} in high memory, each another part \
             of it. The CPU works out its answer before each"
        ))?;
        let mut times = Times::NONE;
        let equal = self.own.products.equal;
        let start = self.going.board.now();
        let mut last = start;
        for tile in 0..tiles {
            let vector = tile % VECTORS;
            loop {
                let matrix = self.own.matrix.as_mut().ok_or(NO_MEMORY)?;
                let is_more = matrix.work_out_tile(tile, vector);
                self.serve_soon(&mut last)?;
                if !is_more.map_err(|why| self.wrong(Wrong::Asked(why)))? {
                    break;
                }
            }
            let task = Task {
                from: Source::Tile(tile),
                vector,
                copy: None,
            };
            times.add(self.product(submitted, task)?);
            last = self.going.board.now();
        }
        let all = self.going.since(start);
        self.serve()?;
        self.look_at_matrix()?;
        let begun = self.own.vector.as_ref().map_or(0, |vector| vector.begun());
        self.after_part("the weights in high memory", &times, begun - tiles)?;
        self.tell_speed(shape, &times);
        let equal = self.own.products.equal - equal;
        self.going.tell(format_args!(
            "the weights in high memory: bits equal to the CPU's in {equal} of {tiles}. {} ms in \
             all, most of them for the CPU's answers",
            all / 1000
        ));
        self.serve()?;
        check_clocks(self.going)
    }

    /// The sums of all weights in high memory. After a failure nobody looks
    /// after the PMU, and this ends when the board must go off.
    #[inline(never)]
    pub(super) fn look_at_window(&mut self, passed: bool) -> Result<(), Failure> {
        let matrix = self.own.matrix.as_ref();
        let Some(weights) = matrix.and_then(|matrix| matrix.window()) else {
            return Ok(());
        };
        let start = self.going.board.now();
        for part in weights.parts() {
            let window = self.own.matrix.as_ref().and_then(|matrix| matrix.window());
            let board = &mut *self.going.board;
            let clean = |piece| board.clean_and_invalidate(piece);
            let looked = window.ok_or(NO_MEMORY)?.look(part, clean);
            looked.map_err(|why| self.wrong(why))?;
            if passed {
                self.serve()?;
            }
            self.going.board.boundary().map_err(Failure::Stopped)?;
        }
        let took = self.going.since(start) / 1000;
        self.going.tell(format_args!(
            "the weights in high memory are as they were written, looked at in {took} ms"
        ));
        Ok(())
    }

    fn shape_from(&self, from: Source) -> Result<Shape, Failure> {
        let matrix = self.own.matrix.as_ref().ok_or(NO_MEMORY)?;
        Ok(matrix.shape_of(from))
    }

    fn timed_product(&mut self, submitted: &Submitted, task: Task) -> Result<Took, Failure> {
        let start = self.going.board.now();
        let kernel = self.product(submitted, task)?;
        let beside = self.going.since(start).saturating_sub(kernel);
        Ok(Took { kernel, beside })
    }

    fn shape(&self, number: usize) -> Result<Shape, Failure> {
        let matrix = self.own.matrix.as_ref().ok_or(NO_MEMORY)?;
        Ok(matrix.shape(number))
    }

    /// Some launches, and then a look at everything. `first` of all products.
    #[inline(never)]
    fn part(
        &mut self,
        submitted: &Submitted,
        name: &str,
        first: usize,
        shape_of: impl Fn(usize) -> usize,
        count: usize,
    ) -> Result<(), Failure> {
        let mut times = Times::NONE;
        let mut of_shapes: OfShapes = [Times::NONE; SHAPES.len()];
        let equal = self.own.products.equal;
        let start = self.going.board.now();
        for number in 0..count {
            let shape = shape_of(number);
            // Every shape gets every vector: 4 and 5 have no common divisor.
            let vector = (first + number) % VECTORS;
            let task = Task {
                from: Source::Region(shape),
                vector,
                copy: None,
            };
            let took = self.product(submitted, task)?;
            times.add(took);
            of_shapes[shape].add(took);
        }
        let all = self.going.since(start);
        self.serve()?;
        self.look_at_matrix()?;
        let begun = self.own.vector.as_ref().map_or(0, |vector| vector.begun());
        self.after_part(name, &times, begun - count)?;
        for (number, times) in of_shapes.iter().enumerate() {
            if times.count > 0 {
                // Up to five lines: together they would take 50 ms.
                self.serve()?;
                self.tell_speed(self.shape(number)?, times);
            }
        }
        let equal = self.own.products.equal - equal;
        self.going.tell(format_args!(
            "{name}: bits equal to the CPU's in {equal} of {count}. {} us for each launch beside \
             the kernel's",
            all.saturating_sub(times.sum) / count as u64
        ));
        self.serve()?;
        // Also the memory's rate, which the power controller may change.
        check_clocks(self.going)
    }

    fn tell_speed(&mut self, shape: Shape, times: &Times) {
        let bytes = shape.weight_bytes() as u64;
        let [least, mean] = [times.most, times.mean()].map(|time| speed(bytes, time));
        self.going.tell(format_args!(
            "{shape}: {} times, {} us in the mean, {} us at most. {}.{:02} GB/s of weights in the \
             mean, {}.{:02} at least",
            times.count,
            times.mean(),
            times.most,
            mean / 100,
            mean % 100,
            least / 100,
            least % 100
        ));
    }

    /// One launch from its memory to the comparison of all its results. Returns
    /// the microseconds until its mark was seen.
    fn product(&mut self, submitted: &Submitted, task: Task) -> Result<u64, Failure> {
        self.serve()?;
        let vector = self.own.vector.as_mut().ok_or(NO_MEMORY)?;
        let matrix = self.own.matrix.as_mut().ok_or(NO_MEMORY)?;
        let memory = self.memory.as_mut().ok_or(NO_MEMORY)?;
        let launch = vector.begun();
        let wrong = |why| Failure::Launch(launch as u32 + 1, why);
        let board = &mut *self.going.board;
        let clean = |piece| board.clean_and_invalidate(piece);
        let ready = matrix.prepare(task, vector, memory, clean).map_err(wrong)?;
        let took = self.ring_and_finish(submitted, launch, ready.launch)?;

        let matrix = self.own.matrix.as_ref().ok_or(NO_MEMORY)?;
        let result = matrix.compare(ready.place);
        let shape = matrix.shape_of(task.from);
        match result {
            Ok(bits) if bits.other == 0 => self.own.products.equal += 1,
            Ok(bits) => self.going.tell(format_args!(
                "NOTE: launch {}, {shape}: BITS DIFFER from the CPU's in {} of {} rows, first row \
                 {}. All of them are near enough",
                launch + 1,
                bits.other,
                shape.rows,
                bits.first
            )),
            Err(why) => {
                // Before the next look, which may find other ones.
                self.tell_detail(ready.place);
                let later = self.look_later_at_products(ready.place, why);
                return first_and_second(Err(why), later)
                    .map_err(wrong)
                    .and(Ok(took));
            }
        }
        let matrix = self.own.matrix.as_ref().ok_or(NO_MEMORY)?;
        let board = &mut *self.going.board;
        matrix
            .look_beside(ready.place, |piece| board.clean_and_invalidate(piece))
            .map_err(wrong)?;
        // A fault that left the results alone.
        self.trouble()?;
        self.own.products.right += 1;
        Ok(took)
    }

    /// Start a launch, the one with this number counted from 0, and wait until
    /// its results are in memory. Returns the microseconds until its mark was
    /// seen.
    pub(super) fn ring_and_finish(
        &mut self,
        submitted: &Submitted,
        launch: usize,
        checked: CheckedLaunch<'static>,
    ) -> Result<u64, Failure> {
        self.going.check()?;
        self.going.board.may_begin().map_err(Failure::NotAccepted)?;
        self.lap(Lap::Prepare);
        // Before the doorbell, so that no kernel looks faster than it is.
        let rung = self.going.board.now();
        self.start(submitted, &checked)?;

        let mut hands = OnTheWindow {
            step: self,
            launch,
            rung,
            round: ROUND_US,
            took: 0,
            flushed: 0,
        };
        let finished = finish(&mut hands, checked)?;
        let took = hands.took;
        let vector = self.own.vector.as_mut().ok_or(NO_MEMORY)?;
        vector.ended(finished.into_idle());
        self.lap(Lap::Drop);
        Ok(took)
    }

    /// Whether wrong results still become right. The launch has failed either
    /// way, but a kernel that computes wrong is another fault than one whose
    /// results come late.
    #[inline(never)]
    fn look_later_at_products(&mut self, place: usize, first: Wrong) -> Result<(), Wrong> {
        let start = self.going.board.now();
        let last = self.look_later(Err(first), |step| {
            let matrix = step.own.matrix.as_ref().ok_or(NO_MEMORY)?;
            let board = &mut *step.going.board;
            Ok(matrix.compare_again(place, |piece| board.clean_and_invalidate(piece)))
        });
        let after = self.going.since(start) / 1000;
        match last {
            Ok(()) => self.going.tell(format_args!(
                "THEY CAME LATE: after {after} ms more all of them are right"
            )),
            Err(why) => self
                .going
                .tell(format_args!("after {after} ms more still not right: {why}")),
        }
        last
    }

    /// What the wrong results of a launch have in common.
    #[inline(never)]
    fn tell_detail(&mut self, place: usize) {
        let matrix = self.own.matrix.as_ref();
        let Some(detail) = matrix.and_then(|matrix| matrix.detail(place)) else {
            return;
        };
        let Detail {
            shape,
            vector,
            row,
            found,
            answer,
            most,
            count,
            blocks,
            fits,
        } = detail;
        self.going.tell(format_args!(
            "{shape} with vector {vector}: {count} rows are wrong, in {blocks} of {} blocks",
            shape.grid().blocks[0]
        ));
        self.going.tell(format_args!(
            "row {row}: {:e}, wanted {:e}, off by {most:e} at most",
            f32::from_bits(found),
            answer.exact
        ));
        if let Some(other) = fits {
            self.going.tell(format_args!(
                "all of them are the right ones for vector {other}"
            ));
        }
    }

    /// Where in the minute a launch was, counted from 0 over all of the boot.
    pub(super) fn tell_place(&mut self, launch: usize) {
        let Some(number) = launch.checked_sub(LAUNCHES + PRODUCTS) else {
            return;
        };
        self.going.tell(format_args!(
            "in the minute: token {}, launch {} of its {ROUND}, vector {} at place {} of \
             {COPIES}. Its memory is place {}, and its entry of the ring {}",
            number / ROUND + 1,
            number % ROUND + 1,
            task_of_minute(number).vector,
            number % COPIES + 1,
            place_of(launch),
            entry_of(launch)
        ));
    }

    /// The weights in parts, with a look after the PMU between, then the rest.
    #[inline(never)]
    pub(super) fn look_at_matrix(&mut self) -> Result<(), Failure> {
        let Some(matrix) = &self.own.matrix else {
            return Ok(());
        };
        for part in matrix.parts() {
            let matrix = self.own.matrix.as_ref().ok_or(NO_MEMORY)?;
            let board = &mut *self.going.board;
            let looked = matrix.look_at_weights(part, |piece| board.clean_and_invalidate(piece));
            looked.map_err(|why| self.wrong(why))?;
            self.serve()?;
        }
        let matrix = self.own.matrix.as_ref().ok_or(NO_MEMORY)?;
        let board = &mut *self.going.board;
        let looked = matrix.look_at_rest(|piece| board.clean_and_invalidate(piece));
        looked.map_err(|why| self.wrong(why))
    }

    /// The end of a good step 9.
    pub(super) fn products_were_right(&mut self) {
        let not_seen = self.not_seen();
        let all = self.own.matrix.as_ref().map_or(0, |all| all.planned());
        let Products { right, equal, .. } = self.own.products;
        self.going.tell(format_args!(
            "THE MATRIX PRODUCT IS RIGHT: {right} of {all}, bits equal in {equal} of {all}. Error words not seen: {not_seen}"
        ));
    }
}
