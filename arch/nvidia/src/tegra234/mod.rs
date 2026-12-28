// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The GPU of the Jetson Orin (GA10B) on the bare board (OpenSpec
//! `orin-ga10b-compute-v1`), one numbered step at a time.
//!
//! No hardware access here: [`steps`] works through the [`Board`] trait, so
//! all of it is tested on a PC. `arch/aarch64/src/gpu.rs` is the real board.
//!
//! What must hold, and where:
//!
//! | Rule | Where |
//! |---|---|
//! | No register access before power and clocks | [`access::Powered`] is the only way to a window, and only the power controller's answers make one |
//! | No other register than those of the step | [`access::Window`] looks at the step's list first |
//! | Only listed requests to the power controller | `Request::is_for_gpu` in the kernel's client |
//! | A line on serial before each new part of the GPU | [`access::Window`] prints it itself |
//! | Memory for the GPU is never given back or handed out twice | [`region::Region`] cannot be freed or cloned |
//! | Only firmware that is known | [`firmware`] has names, sizes and checksums |
//! | Every constant has a public source | [`regs`], compared with `sources.md` by a test |

pub mod access;
pub mod firmware;
pub mod lines;
pub mod node;
pub mod region;
pub mod regs;
pub mod steps;
pub mod window;

#[cfg(test)]
mod simulator;
#[cfg(test)]
mod sources;
#[cfg(test)]
mod tests;

pub use steps::{parse_limit, run, Board, End, Memory, LAST_STEP};
