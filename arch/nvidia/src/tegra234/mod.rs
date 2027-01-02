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
//! | Addresses go to the GPU only as a page of that memory | [`access::Window`] takes a [`region::Piece`], not a number |
//! | Register lists from a file are checked before the first write | [`netlist`] alone makes them, the window looks again |
//! | Only firmware that is known | [`firmware`] has names, sizes and checksums, `acr_files` looks at the form as well |
//! | The signed loader gets only an image that was checked in memory | the window's `hand_over` and `start` take an [`acr_walk::Walked`] |
//! | The signed loader is started once in a boot | `start` consumes the one [`region::OneStart`], which the region gives out once |
//! | The PMU gets only memory that was checked where it lies | the window's `tell_pmu`, `forget_tables` and `start_pmu` take a [`pmu_walk::WalkedPmu`] |
//! | The PMU is started once in a boot | `start_pmu` consumes the one [`region::OnePmuStart`] |
//! | The PMU gets only the commands "set region" and "load", never one about power, clocks or load sampling | `pmu::Command` has no other |
//! | No register of the running PMU's before a look whether it is open | its functions want a `pmu::Open`, the simulator looks again |
//! | After step 5 only a power cut: no second try, no warm restart | [`End`] has nothing else for it |
//! | Step 6 uses only the copy engine's own runlist, PBDMA and channel table, step 7 only the graphics engine's | the window's `may_use_...` take what the device table and the runlist said, and a window for a new step knows none |
//! | The GPU finds only a channel that was checked where it lies | the window's `bind_bar2` and `name_runlist` take what only a second reader makes: a [`channel_walk::CheckedChannel`] or a [`context_walk::CheckedChannel`] |
//! | One channel for the copy and one for the graphics engine in a boot | `submit` consumes a [`region::OneChannel`], of which the region gives out one for each, and nothing after a failure rings the doorbell |
//! | No doorbell before the submit | `ring` takes what `submit` returns, and step 8 rings only with a checked launch: `start` in `vector_run.rs` |
//! | The GPU cannot write to memory above the region | the page tables refuse it for a piece of [`region::High`] or [`region::Window`], and [`context_walk`] permits the window only read-only and in its own place |
//! | Memory of a launch is written again only when it has ended | [`launch_walk::Idle`] alone writes it, and there is none while a launch runs |
//! | The graphics engine stays out of reset | the window's `switch_engines` writes nothing without its bit |
//! | The GPU's page tables lead only to pieces of that memory | [`page_tables`] takes no number for one |
//! | The GPU gets only page tables that were checked in memory | [`page_walk::Checked`] alone has their address |
//! | The probe after step 6 writes nothing to the graphics engine or its runlist | the window's `may_only_read`, and its list has them only to read |
//! | Only an image that our own build could have made is used | [`image::Image`] has kernels only after it was read in full, and refuses what it does not know |
//! | The GPU starts only a launch that was checked where it lies | [`launch_walk::CheckedLaunch`] is what a doorbell needs, and only the second reader makes one |
//! | A matrix product stays in its memory | the kernel's own loops end by rows and columns, and [`launch_walk`] compares these with the memory that each address leads to |
//! | The CPU does no product that the GPU has failed at | `answer_run.rs` keeps the first failure, rings no doorbell after it, and the step fails with it, whatever the model says |
//! | One launch at a time | [`launch_walk::Idle`] goes into the launch, and comes back only after the finish sequence |
//! | Kernels write only to memory of their own | the channel's tables show everything else that a kernel can reach as read-only, but its marks and descriptors; `vector.rs` and `matrix.rs` look at all of it after each part of steps 8 to 10 |
//! | FECS and the graphics engine get only a context that was checked where it lies | the window's `ask_fecs` and `write_buffers` take a [`context_walk::CheckedContext`], and only the second reader makes one |
//! | The channel gets only an image that FECS has saved | [`context_walk::SavedImage`] needs FECS's own five marks |
//! | Lists for the first context are checked in full before the first write | [`context_lists`] alone makes them, and the window takes nothing but their entries |
//! | Of a register that others use as well only our bits change | `Use::Change` in [`regs`] names them, the window's `change` looks |
//! | A method of FECS that got no answer is followed by none | `first_context.rs` asks for "bind" and "save" once each, and ends with the first failure |
//! | An error answer is never a result | the window's `wait_patiently` looks at no bit of one |
//! | Every constant has a public source | [`regs`], compared with `sources.md` by a test |

pub mod access;
mod acr;
pub mod acr_files;
pub mod acr_image;
pub mod acr_walk;
pub mod answer;
mod answer_run;
mod buffers;
mod channel;
mod channel_run;
pub mod channel_walk;
mod commands;
mod compute;
mod context;
pub mod context_lists;
mod context_report;
pub mod context_walk;
mod copy;
mod copy_ask;
mod copy_report;
mod copy_stop;
mod devices;
mod falcons;
mod finish;
pub mod firmware;
mod first_context;
mod floorsweep;
pub mod image;
mod instance;
pub mod launch;
mod launch_commands;
mod launch_times;
pub mod launch_walk;
pub mod lines;
pub mod matrix;
mod matrix_run;
pub mod netlist;
pub mod node;
pub mod page_tables;
pub mod page_walk;
mod pmu;
mod pmu_log;
mod pmu_memory;
pub mod pmu_walk;
mod prepare;
mod probe;
mod programs;
pub mod region;
pub mod regs;
mod report;
pub mod steps;
pub mod vector;
mod vector_run;
mod weights;
pub mod window;

#[cfg(test)]
mod acr_reference;
#[cfg(test)]
mod acr_simulator;
#[cfg(all(test, unix))]
mod acr_tests;
#[cfg(all(test, unix))]
mod answer_tests;
#[cfg(test)]
mod context_lists_tests;
#[cfg(test)]
mod context_simulator;
#[cfg(all(test, unix))]
mod context_tests;
#[cfg(test)]
mod copy_simulator;
#[cfg(all(test, unix))]
mod copy_tests;
#[cfg(all(test, unix))]
mod first_context_tests;
#[cfg(test)]
mod image_tests;
#[cfg(test)]
mod launch_reference;
#[cfg(all(test, unix))]
mod launch_tests;
#[cfg(all(test, unix))]
mod matrix_case_tests;
#[cfg(all(test, unix))]
mod matrix_tests;
#[cfg(all(test, unix))]
mod page_tests;
#[cfg(test)]
mod pmu_simulator;
#[cfg(all(test, unix))]
mod pmu_tests;
#[cfg(all(test, unix))]
mod prepare_tests;
#[cfg(all(test, unix))]
mod probe_tests;
#[cfg(test)]
mod simulator;
#[cfg(test)]
mod sources;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod vector_simulator;
#[cfg(all(test, unix))]
mod vector_tests;

pub use commands::Form;
pub use copy::{parse_choice, Case, Choice, MAX_CHOICE_FILE};
pub use probe::{parse_probe, MAX_PROBE_FILE};
pub use steps::{
    highest_step, parse_limit, run, Board, End, Memory, ANSWER_STEP, COPY_STEP, KERNEL_STEP,
    LAST_STEP,
};
