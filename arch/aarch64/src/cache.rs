// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Cache maintenance by address, for memory that the GPU reads or writes too
//! (OpenSpec `orin-ga10b-compute-v1`, design decision 10).
//!
//! There is no function that only invalidates: it would throw away what the
//! CPU wrote and what is not in memory yet, also beside the wanted bytes on
//! the same line.

#![cfg(all(feature = "orin-gpu", target_os = "uefi"))]

use core::arch::asm;

use smallaios_arch_nvidia::tegra234::lines;

/// Do `each` for every line of the memory, then wait until all are done.
fn for_lines(start: u64, length: u64, each: impl Fn(u64)) {
    let ctr: u64;
    // SAFETY: reading this register has no side effects.
    unsafe { asm!("mrs {}, ctr_el0", out(reg) ctr, options(nomem, nostack, preserves_flags)) };
    // Memory that exists has an end, and a line's size is a power of two.
    lines::covering(start, length, lines::size(ctr))
        .into_iter()
        .flatten()
        .for_each(each);
    // SAFETY: a barrier has no other effect. Not `nomem`: the compiler must
    // finish its writes before and start its reads after.
    unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
}

/// Write what the CPU changed to memory, so that the GPU sees it.
///
/// # Safety
/// The memory must be mapped.
pub unsafe fn clean(start: u64, length: u64) {
    for_lines(start, length, |line| {
        // SAFETY: mapped, as the caller promises. Changes no content.
        unsafe { asm!("dc cvac, {}", in(reg) line, options(nostack, preserves_flags)) }
    });
}

/// The same, and forget the lines: the next read is from memory. A line that
/// the CPU did not change since its last cleaning is not written, so what the
/// GPU put there stays.
///
/// # Safety
/// The memory must be mapped.
pub unsafe fn clean_and_invalidate(start: u64, length: u64) {
    for_lines(start, length, |line| {
        // SAFETY: mapped, as the caller promises. Changes no content.
        unsafe { asm!("dc civac, {}", in(reg) line, options(nostack, preserves_flags)) }
    });
    // Compared by `scripts/test-orin-gpu.sh`: QEMU has no caches to try it on.
    #[cfg(feature = "cooling-test")]
    crate::gpu_test::show_cleaned(start, length);
}
