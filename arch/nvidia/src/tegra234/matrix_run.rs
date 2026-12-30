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
//! **What decides** is in `matrix.rs`: how far each result may be off. That is
//! arithmetic and no guess about this chip. Speed, the memory's rate, and
//! whether the bits are the CPU's are told and never judged.
//!
//! The CPU works out its answers before the first launch, so it never competes
//! with the GPU for memory while a time is taken.

use super::access::Submitted;
use super::channel_run::NO_MEMORY;
use super::compute::Step;
use super::context_report::Reached;
use super::finish::finish;
use super::matrix::{Detail, Shape, Task, SHAPES, VECTORS};
use super::programs::check_clocks;
use super::region;
use super::steps::{check_guards, Board, Failure};
use super::vector::Wrong;
use super::vector_run::{first_and_second, OnTheWindow, Times};

const STEP_9_MS: u64 = 20_000;
/// A launch takes from 80 us to some milliseconds, and its time shall say how
/// fast the memory is.
const ROUND_US: u64 = 20;
/// Launches of the third part for each shape, and of the fourth part.
const EACH: usize = 5;
const LARGEST: usize = 10;
/// All of them.
pub(super) const PRODUCTS: usize = 1 + SHAPES.len() + EACH * SHAPES.len() + LARGEST;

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
const fn speed(bytes: u64, microseconds: u64) -> u64 {
    let time = if microseconds == 0 { 1 } else { microseconds };
    bytes / 10 / time
}

/// The times of each shape in a part.
type OfShapes = [Times; SHAPES.len()];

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
        self.going.renew(STEP_9_MS);
        self.going.tell(format_args!(
            "GPU step 9: matrix products, {PRODUCTS} launches, one at a time. Any failure \
             switches the board off"
        ));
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
        self.going.next(format_args!(
            "ring the doorbell for product 1 of {PRODUCTS}: a matrix of {shape} and a vector"
        ))?;
        self.part(submitted, "the first product", 0, |_| 0, 1)?;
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
            let took = self.product(submitted, Task { shape, vector })?;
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
        self.going.check()?;
        self.going.board.may_begin().map_err(Failure::NotAccepted)?;
        // Before the doorbell, so that no kernel looks faster than it is.
        let rung = self.going.board.now();
        self.start(submitted, &ready.launch)?;

        let mut hands = OnTheWindow {
            step: self,
            launch,
            rung,
            round: ROUND_US,
            took: 0,
        };
        let finished = finish(&mut hands, ready.launch)?;
        let took = hands.took;
        let vector = self.own.vector.as_mut().ok_or(NO_MEMORY)?;
        vector.ended(finished.into_idle());

        let matrix = self.own.matrix.as_ref().ok_or(NO_MEMORY)?;
        let result = matrix.compare(ready.place);
        let shape = matrix.shape(task.shape);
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
        let Products { right, equal, .. } = self.own.products;
        self.going.tell(format_args!(
            "THE MATRIX PRODUCT IS RIGHT: {right} of {PRODUCTS}, bits equal in {equal} of \
             {PRODUCTS}. Error words not seen: {not_seen}"
        ));
    }
}
