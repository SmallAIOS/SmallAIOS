// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Builds with the `contained` feature: somebody more trusted owns the
//! board's fan, power controller and power switch, and runs this kernel
//! beside other things (OpenSpec `orin-thermal-fan-v1`, task 7.2).
//!
//! Stands in for both `cooling` and `heat`, which are not compiled at all.
//! `scripts/check-contained-image.sh` checks the finished file.
//!
//! The temperature is unknown until the trusted side supplies one. No link
//! to it exists yet, so this build accepts no work.

#![cfg(all(feature = "uefi", target_os = "uefi"))]

use core::ffi::c_void;

use smallaios_kernel::thermal::Unknown;
use smallaios_kernel::work_gate::{self, Reason};

use crate::{interrupts, uart};

/// Whether this build may leave UEFI here. Started at EL2, there is nobody
/// above it: UEFI would stop the fan on the way out, and this build could
/// neither start it again nor switch the board off.
pub fn may_leave_uefi() -> bool {
    interrupts::current_el() == 1
}

/// Nothing to take charge of.
///
/// # Safety
/// None needed; the other builds have a condition here.
pub unsafe fn take_charge(_dtb: *const c_void) {
    work_gate::refuse(Reason::TemperatureUnknown);
}

pub fn start(_vectors: bool) {
    work_gate::refuse(Reason::TemperatureUnknown);
    uart::puts("[temp] Contained build: cooling and power belong to the trusted side.\n");
    uart::puts("[temp] It supplies no temperature yet, so no work is accepted\n");
}

pub fn after_timer(running: bool) -> bool {
    running
}

pub fn end_fatal() -> ! {
    interrupts::irq_mask();
    crate::tick::stop();
    work_gate::refuse(Reason::PoweringOff);
    crate::halt_loop()
}

pub fn poll() {}

pub fn watch() {}

/// The trusted side supplies none yet.
#[cfg(feature = "llm")]
pub fn millidegrees() -> Option<i32> {
    None
}

pub fn heartbeat_fields() {
    uart::puts(" temp_c=unknown:");
    uart::puts(Unknown::NotSupplied.name());
    uart::puts(" fan=not-ours rotation=not-checked work=");
    uart::puts(work_gate::refused().map_or("accepted", |reason| reason.name()));
}
