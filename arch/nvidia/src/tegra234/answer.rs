// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step 10: where a model on the CPU and the GPU meet (design decision 26).
//!
//! This crate knows no model, and the runtime no GPU. `arch/aarch64` has both,
//! and joins them here: it gives the steps a [`Model`], and the step gives the
//! model a [`Gpu`] while the channel is open.
//!
//! **An error is final.** After the first one [`Gpu`] rings no doorbell any
//! more, whatever the model does, and the step fails with that error, whatever
//! the model says.

use alloc::string::String;
use core::fmt;

use smallaios_kernel::work_gate::Reason;

/// One launch of `mv_panel` with weights of the model's copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Product {
    /// The first byte of its weights in the copy, at a multiple of 256.
    pub at: usize,
    /// A multiple of 128.
    pub rows: usize,
    /// A multiple of 4.
    pub cols: usize,
}

/// The three parts of step 10.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// All products of one token, each result compared by the CPU.
    Compared,
    /// The answer, whose time is taken. Nothing of it is worked out twice.
    Answer,
    /// The same tokens once more, each result compared by the CPU.
    Checked,
}

/// What a model says about one part: products with a weight matrix, one for
/// each vector, and the launches that these took.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Count {
    pub products: usize,
    pub launches: usize,
}

/// What a model says after all parts. The step judges only the counts: what the
/// CPU has found wrong is an [`Ended`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Said {
    pub compared: Count,
    pub answer: Count,
    pub checked: Count,
    /// Products in which every bit is the CPU's: of the compared token, and of the
    /// second pass.
    pub equal: [usize; 2],
    /// The largest error in the second pass, as a part of what is permitted.
    pub worst: f64,
    /// Positions at which the logits of the answer have the bits of the second
    /// pass's.
    pub positions: usize,
    /// Products of the answer whose results reach none of these logits, so that no
    /// one vouches for them.
    pub unseen: usize,
    /// The largest distance of a logit of the answer from the CPU's in this
    /// boot. A wrong product that leaves the words alone shows only here.
    pub farthest: f32,
    /// A larger distance than this wants an explanation.
    pub usual: f32,
}

/// Why a model has ended early.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The GPU's side knows why.
    Gpu,
    /// The work gate, in the middle or at the start of a piece of work.
    Stopped(Reason),
    Refused(Reason),
    /// Something is wrong with what came out. The model has told the details.
    Wrong(&'static str),
}

/// What step 10 gives to the model.
pub trait Gpu {
    /// A part begins. The one before it is looked at first.
    fn begin(&mut self, part: Part) -> Result<(), Ended>;
    /// Multiply weights of the copy with `input`, as many numbers as columns,
    /// and get the first `output.len()` results.
    fn multiply(
        &mut self,
        product: Product,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<(), Ended>;
    /// The CPU works for itself. To be called at least every few milliseconds:
    /// the PMU wants to be looked after every 100 ms.
    fn between(&mut self) -> Result<(), Ended>;
    /// A line in the log.
    fn tell(&mut self, line: fmt::Arguments<'_>);
}

/// A model in the CPU's memory, whose answer is known already. The steps only
/// borrow it, for ever: to free its many pieces of memory may take longer than
/// the PMU can wait, and after a failure the channel must be stopped first.
pub trait Model {
    /// Bytes of the copy of its weights for the GPU.
    fn bytes(&self) -> usize;
    /// Write the copy. Asks `go_on` at least every few milliseconds, and ends
    /// with an error when that says no.
    fn fill(&self, copy: &mut [u8], go_on: &mut dyn FnMut() -> bool) -> Result<(), String>;
    /// Whether each weight is where the kernel will look for it, by another
    /// statement of the order than that of [`Self::fill`].
    fn check(&self, copy: &[u8], go_on: &mut dyn FnMut() -> bool) -> Result<(), String>;
    /// Compare the products of one token, give the answer, and compare all products
    /// of a second pass over it.
    fn answer(&mut self, gpu: &mut dyn Gpu) -> Result<Said, Ended>;
}
