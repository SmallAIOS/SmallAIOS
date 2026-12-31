// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! SmallAIOS Kernel Core
//!
//! Provides the fundamental kernel services for AI inference workloads:
//! - Physical and virtual memory management (buddy allocator, slab allocator, tensor pool)
//! - Cooperative task scheduler with async executor
//! - Syscall dispatch interface
//! - Interrupt handling

#![no_std]

extern crate alloc;

pub mod auth;
pub mod boot_success;
pub mod cores;
pub mod fdt;
pub mod hal;
pub mod mem;
pub mod model_files;
pub mod safety;
pub mod sched;
pub mod screen;
pub mod spec_exec;
pub mod state;
pub mod syscall;
pub mod tegra234;
pub mod thermal;
/// Whether inference work may run. Lives in `sched-types`, because the ONNX
/// runtime asks it and must not depend on the kernel.
pub use smallaios_sched_types::work_gate;

#[cfg(feature = "verified-boot")]
pub mod boot_integrity;

/// Kernel version. Sourced from the workspace `Cargo.toml` package
/// version at compile time so the constant tracks `cargo-release`
/// bumps automatically rather than drifting against a hardcoded
/// string.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Kernel name
pub const NAME: &str = "SmallAIOS";
