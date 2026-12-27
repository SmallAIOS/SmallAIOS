// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! TEST BUILD, QEMU ONLY. The Tegra234 UEFI boot path on QEMU's `virt`
//! machine: leave UEFI, drop to EL1, run the tick.
//!
//! It shares all of that code with `smallaios-uefi`. The addresses, the
//! console and the device-tree name it insists on are QEMU's, so it refuses
//! to run on anything else, a Jetson included.

#![no_std]
#![no_main]

extern crate smallaios_arch_aarch64;
