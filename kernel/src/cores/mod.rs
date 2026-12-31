// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Further cores that only compute (OpenSpec `orin-baremetal-llm-cpu-v1`,
//! design decision 9).
//!
//! The first core runs the system. The others get parts of one product from
//! it and nothing else: no heap, no console, no interrupt. Nothing here knows
//! a machine: [`handover`] (in `sched-types`, because the runtime uses it too)
//! is the hand-over between the cores, [`psci`] what
//! the device tree and the firmware say about starting one, [`stages`] the
//! file that asks for them. The machine's part is in the architecture crate.

pub mod psci;
pub mod stages;

pub use smallaios_sched_types::handover::{
    self, Alone, Host, Idle, Job, Lane, Lent, Limits, Pool, State, MOST,
};
