// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step 10: a model answers, and the GPU does every product with one of its
//! weight matrices (design decision 26). On the channel of step 7, after the
//! launches of steps 8 and 9, with the same kernel, the same places for vectors
//! and results, and the model's weights in the window of high memory.
//!
//! 1. All products of one token. The CPU compares each result.
//! 2. The answer. The CPU works out no product a second time.
//!
//! **What decides about a launch of the answer:** its mark in time, every row
//! written, every result a number, the memory beside them, error words. About
//! the products of the first part also the bound of `onnx-rt`, and about the
//! answer its words: those that the CPU gave before.
//!
//! **After a failure the CPU does not step in.** The first one is kept in
//! [`OnTheChannel`], which starts nothing any more, and ends the step.
//!
//! **While the CPU works** between two products, [`Gpu::between`] looks after the
//! PMU. The longest time without a chance for that is told.

use alloc::boxed::Box;
use core::fmt;

use super::access::Submitted;
use super::answer::{Count, Ended, Gpu, Model, Part, Product};
use super::channel_run::NO_MEMORY;
use super::compute::Step;
use super::context_report::Reached;
use super::launch::{entry_of, place_of};
use super::matrix::{Shape, COPIES};
use super::matrix_run::{speed, LOOK_EVERY_US};
use super::programs::check_clocks;
use super::steps::{check_guards, Board, Failure};
use super::vector_run::{first_and_second, Times};

/// By the times of step 9 on the board, all of it takes about 15 s.
const STEP_10_MS: u64 = 60_000;
/// The PMU wants somebody to look at it so often.
const PMU_US: u64 = 100_000;

/// What the GPU did in one part.
#[derive(Debug, Clone, Copy)]
struct OfPart {
    kernels: Times,
    /// What a launch takes beside its kernel.
    beside: Times,
    /// Bytes of weights.
    bytes: u64,
    /// Microseconds from its beginning to its end.
    all: u64,
}

impl OfPart {
    const NONE: Self = Self {
        kernels: Times::NONE,
        beside: Times::NONE,
        bytes: 0,
        all: 0,
    };
}

/// What is told of step 10 at the end.
#[derive(Debug, Clone, Copy)]
pub(super) struct Answered {
    parts: [OfPart; 2],
    counts: [Count; 2],
    /// The longest time between two looks after the PMU.
    longest: u64,
}

impl Answered {
    pub const NONE: Self = Self {
        parts: [OfPart::NONE; 2],
        counts: [Count {
            products: 0,
            launches: 0,
        }; 2],
        longest: 0,
    };
}

/// The GPU as the model sees it.
struct OnTheChannel<'x, 'a, 'b, B: Board> {
    step: &'x mut Step<'a, 'b, B>,
    submitted: &'x Submitted,
    /// The first one, and the last thing that happens here.
    failure: Option<Failure>,
    part: Option<Part>,
    began: u64,
    /// When all memory was looked at last.
    looked: u64,
}

impl<B: Board> Gpu for OnTheChannel<'_, '_, '_, B> {
    fn begin(&mut self, part: Part) -> Result<(), Ended> {
        self.unless_failed(|me| {
            me.end_part()?;
            me.begin_part(part)
        })
    }

    fn multiply(
        &mut self,
        product: Product,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<(), Ended> {
        self.unless_failed(|me| me.launch(product, input, output))
    }

    fn between(&mut self) -> Result<(), Ended> {
        self.unless_failed(Self::serve)
    }

    fn tell(&mut self, line: fmt::Arguments<'_>) {
        self.step.going.tell(line);
    }
}

impl<B: Board> OnTheChannel<'_, '_, '_, B> {
    fn unless_failed(
        &mut self,
        work: impl FnOnce(&mut Self) -> Result<(), Failure>,
    ) -> Result<(), Ended> {
        if self.failure.is_none() {
            self.failure = work(self).err();
        }
        self.failure.map_or(Ok(()), |_| Err(Ended::Gpu))
    }

    fn serve(&mut self) -> Result<(), Failure> {
        self.step.serve()
    }

    fn begin_part(&mut self, part: Part) -> Result<(), Failure> {
        let step = &mut *self.step;
        match part {
            Part::Compared => {
                step.reached = Reached::Compared;
                step.going.next(format_args!(
                    "ring the doorbell for all products of one token of the model. The CPU \
                     compares each result"
                ))?;
            }
            Part::Answer => {
                step.reached = Reached::Answer;
                step.going.next(format_args!(
                    "ring the doorbell for the answer: every product with a weight matrix"
                ))?;
            }
        }
        self.part = Some(part);
        self.began = self.step.going.board.now();
        self.looked = self.began;
        self.serve()
    }

    fn end_part(&mut self) -> Result<(), Failure> {
        let Some(part) = self.part.take() else {
            return Ok(());
        };
        let all = self.step.going.since(self.began);
        self.step.own.answered.parts[part as usize].all = all;
        self.look()
    }

    /// Everything that is looked at after a part, and all marks.
    fn look(&mut self) -> Result<(), Failure> {
        self.serve()?;
        self.step.look_at_matrix()?;
        self.step.marks_are_there()?;
        check_guards(self.step.going.board)?;
        self.step.look_after_part()?;
        check_clocks(self.step.going)?;
        self.looked = self.step.going.board.now();
        self.serve()
    }

    /// One launch from its memory to its results in the model's hands.
    fn launch(
        &mut self,
        product: Product,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<(), Failure> {
        const NONE: Failure = Failure::Answer("it asks for a product outside of both parts");
        let part = self.part.ok_or(NONE)?;
        self.serve()?;
        if self.step.going.since(self.looked) >= LOOK_EVERY_US {
            self.look()?;
        }
        let start = self.step.going.board.now();
        let kernel = self
            .step
            .product_given(self.submitted, product, input, output)?;
        let all = self.step.going.since(start);
        let of_part = &mut self.step.own.answered.parts[part as usize];
        of_part.kernels.add(kernel);
        of_part.beside.add(all.saturating_sub(kernel));
        of_part.bytes += product.rows as u64 * product.cols as u64 * 2;
        self.serve()
    }
}

impl<B: Board> Step<'_, '_, B> {
    /// Step 9 has passed as far as it can while its channel stays.
    #[inline(never)]
    pub(super) fn begin_step_10(&mut self) -> Result<(), Failure> {
        self.marks_are_there()?;
        self.products_were_right();
        check_guards(self.going.board)?;
        self.going.tell(format_args!(
            "GPU step 9 of {} done. Its channel stays for step 10 and is taken off after it",
            self.own.limit
        ));
        self.own.number = 10;
        self.reached = Reached::Compared;
        self.going.renew(STEP_10_MS);
        self.going.tell(format_args!(
            "GPU step 10: the model answers. The GPU does every product with a weight matrix, and \
             the CPU the rest. Any failure switches the board off, and the CPU does not step in"
        ));
        Ok(())
    }

    #[inline(never)]
    pub(super) fn run_answer(
        &mut self,
        submitted: &Submitted,
        mut model: Box<dyn Model>,
    ) -> Result<(), Failure> {
        let now = self.going.board.now();
        self.gap = Some((now, 0));
        let mut gpu = OnTheChannel {
            step: self,
            submitted,
            failure: None,
            part: None,
            began: now,
            looked: now,
        };
        let mut said = model.answer(&mut gpu);
        // Whatever it says, it has not ended well if the GPU has not.
        if said.is_ok() && gpu.failure.is_none() {
            gpu.failure = gpu.end_part().err();
        }
        if gpu.failure.is_some() {
            said = Err(Ended::Gpu);
        }
        let failure = gpu.failure;
        let counts = said.map_err(|why| match why {
            Ended::Gpu => failure.unwrap_or(Failure::Answer("it ended for no reason")),
            Ended::Stopped(why) => Failure::Stopped(why),
            Ended::Refused(why) => Failure::NotAccepted(why),
            Ended::Wrong(why) => Failure::Answer(why),
        })?;
        for (count, part) in counts.iter().zip(&self.own.answered.parts) {
            // Our own count of doorbells whose launch ended well.
            if count.products == 0 || count.launches as u64 != part.kernels.count {
                return Err(Failure::Answer(
                    "it counts other launches than the GPU has done",
                ));
            }
        }
        self.own.answered.counts = counts;
        self.serve()?;
        // The closing looks are those of every step.
        self.own.answered.longest = self.gap.take().map_or(0, |(_, longest)| longest);
        Ok(())
    }

    /// One launch for the model. Returns the microseconds until its mark was seen.
    fn product_given(
        &mut self,
        submitted: &Submitted,
        product: Product,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<u64, Failure> {
        let vector = self.own.vector.as_mut().ok_or(NO_MEMORY)?;
        let matrix = self.own.matrix.as_mut().ok_or(NO_MEMORY)?;
        let memory = self.memory.as_mut().ok_or(NO_MEMORY)?;
        let launch = vector.begun();
        let wrong = |why| Failure::Launch(launch as u32 + 1, why);
        let board = &mut *self.going.board;
        let clean = |piece| board.clean_and_invalidate(piece);
        let [rows, cols] =
            [product.rows, product.cols].map(|number| u32::try_from(number).unwrap_or(0));
        let weights = (product.at, Shape { rows, cols });
        let ready = matrix
            .prepare_given(weights, input, vector, memory, clean)
            .map_err(wrong)?;
        let took = self.ring_and_finish(submitted, launch, ready.launch)?;

        let matrix = self.own.matrix.as_ref().ok_or(NO_MEMORY)?;
        if let Err(why) = matrix.given(ready.place, output) {
            // As in step 9: results that come late are another fault than none.
            let later = self.look_later(Err(why), |step| {
                let matrix = step.own.matrix.as_ref().ok_or(NO_MEMORY)?;
                let board = &mut *step.going.board;
                Ok(matrix.given_again(ready.place, |piece| board.clean_and_invalidate(piece)))
            });
            first_and_second(Err(why), later).map_err(wrong)?;
        }
        let matrix = self.own.matrix.as_ref().ok_or(NO_MEMORY)?;
        let board = &mut *self.going.board;
        matrix
            .look_beside(ready.place, |piece| board.clean_and_invalidate(piece))
            .map_err(wrong)?;
        // A fault that left the results alone.
        self.trouble()?;
        Ok(took)
    }

    /// Which part of the model's weights the last launch had, counted from 0 over
    /// all of the boot. False if it was none of step 10.
    pub(super) fn tell_given(&mut self, launch: usize) -> bool {
        let last = self.own.matrix.as_ref().and_then(|all| all.last_given());
        let Some((at, shape, copy)) = last else {
            return false;
        };
        let done = self.own.answered.parts.map(|part| part.kernels.count);
        self.going.tell(format_args!(
            "for the model: {} launches of one token, compared, and {} of the answer have ended \
             well. The last one: {shape}, weights from byte {at:#x} of the copy on, its vector at \
             place {} of {COPIES}. Its memory is place {}, and its entry of the ring {}",
            done[0],
            done[1],
            copy + 1,
            place_of(launch),
            entry_of(launch)
        ));
        true
    }

    /// The end of a good step 10.
    #[inline(never)]
    pub(super) fn model_has_answered(&mut self) {
        let Answered {
            parts,
            counts,
            longest,
        } = self.own.answered;
        for (name, part) in ["one token, compared", "the answer"]
            .into_iter()
            .zip(&parts)
        {
            let rate = speed(part.bytes, part.kernels.sum);
            self.going.tell(format_args!(
                "{name}: {} ms in all, {} ms of them in {} launches, {} us each in the mean and {} \
                 at most, and {} us beside each. The kernels read {}.{:02} GB/s of weights",
                part.all / 1000,
                part.kernels.sum / 1000,
                part.kernels.count,
                part.kernels.mean(),
                part.kernels.most,
                part.beside.mean(),
                rate / 100,
                rate % 100
            ));
        }
        self.going.tell(format_args!(
            "at most {longest} us between two looks after the PMU{}",
            if longest >= PMU_US {
                ". NOTE: it wants one every 100 ms"
            } else {
                ""
            }
        ));
        let not_seen = self.not_seen();
        let [compared, answer] = counts;
        self.going.tell(format_args!(
            "THE MODEL HAS ANSWERED WITH ALL ITS MATRIX PRODUCTS ON THE GPU: {} products in {} \
             launches for the answer, and {} in {} for the token compared before. Error words not \
             seen: {not_seen}",
            answer.products, answer.launches, compared.products, compared.launches
        ));
        self.going.tell(format_args!(
            "ON THE CPU: embedding, norms, rotary positions, attention, activation, cache and the \
             choice of each token. So not all of the model ran on the GPU"
        ));
    }
}
