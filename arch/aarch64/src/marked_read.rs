// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! A register read that may fail (OpenSpec `orin-ethernet-rtl8168-v1`, design
//! D1). Only in `pcie-probe` builds.
//!
//! For the length of one load the CPU uses a vector table of this file, with
//! every interrupt masked. If the load ends in a synchronous exception, the
//! caller gets "no answer" and goes on. Then the CPU's "asynchronous abort
//! pending" flag is read (`ISR_EL1`, bit 8, called A in the Arm manual). An
//! abort that is pending is taken here and now, by the same table, so that it
//! neither hits UEFI's handlers nor is blamed on a later read.
//!
//! Before and after, the table of whoever is in charge is in place, UEFI's or
//! the kernel's. So any other fault ends as it always did.
//!
//! # What this cannot catch
//!
//! - A load that never ends. No instruction after it runs.
//! - An error that the chip's firmware at EL3 has claimed for itself
//!   (`SCR_EL3.EA`). It never reaches this kernel. The public firmware of the
//!   chip before this one does claim them: Trusted Firmware-A v2.10,
//!   `plat/nvidia/tegra/soc/t194/platform_t194.mk`, `HANDLE_EA_EL3_FIRST_NS`.
//!   Nobody has looked what the Orin's does.
//! - An error that the bus does not report and answers with made-up data.

#![cfg(all(feature = "pcie-probe", target_os = "uefi"))]

use core::arch::{asm, global_asm};

use crate::interrupts;

/// How many bytes to load.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Width {
    Byte = 1,
    #[cfg(feature = "orin-net")]
    Half = 2,
    Word = 4,
}

/// Why a read gave no answer, with the CPU's description of the error.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NoAnswer {
    /// The load itself faulted.
    Fault { syndrome: u64, address: u64 },
    /// It returned a value, and an abort was pending afterwards.
    Abort { syndrome: u64 },
}

/// Filled in by the assembly below.
#[repr(C)]
#[derive(Default)]
struct Outcome {
    value: u64,
    /// Bit 0: the load faulted. Bit 1: an abort was pending. Bit 2: and it
    /// was taken.
    flags: u64,
    syndrome: u64,
    address: u64,
}

// Registers during the load: x0 address, then value; x1 width; x2 the
// outcome; x3 flags; x4 syndrome; x5 fault address; x9 the old masks; x10 the
// old table; x11 and x12 scratch. The handlers may use them because nothing
// but the code between `begin` and `end` runs under this table.
global_asm!(
    r#"
.macro MARKED_READ el
    .section .text.marked_read_\el, "ax"
    .balign 0x800
marked_read_vectors_\el:
    // From this exception level on either stack pointer: synchronous, IRQ,
    // FIQ, SError.
    .rept 2
    .balign 0x80
    mrs     x4, esr_\el
    mrs     x5, far_\el
    orr     x3, x3, #1
    adr     x11, marked_read_loaded_\el
    msr     elr_\el, x11
    eret
    // Masked, so these two cannot come. If they do, mask them again.
    .rept 2
    .balign 0x80
    mrs     x11, spsr_\el
    orr     x11, x11, #0xC0
    msr     spsr_\el, x11
    eret
    .endr
    // Once only: go back with SErrors masked, whether it is gone or not.
    .balign 0x80
    mrs     x4, esr_\el
    orr     x3, x3, #4
    mrs     x11, spsr_\el
    orr     x11, x11, #0x100
    msr     spsr_\el, x11
    eret
    .endr
    // Nothing runs at a lower level meanwhile.
    .rept 8
    .balign 0x80
    b       .
    .endr
    .balign 0x80

    .global marked_read_\el
marked_read_\el:
    mov     x3, #0
    mov     x4, #0
    mov     x5, #0
    mrs     x9, daif
    msr     daifset, #0xF
    mrs     x10, vbar_\el
    adr     x11, marked_read_vectors_\el
    msr     vbar_\el, x11
    isb
    cbz     x1, marked_read_loaded_\el
    cmp     x1, #1
    b.eq    1f
    cmp     x1, #2
    b.eq    3f
    ldr     w0, [x0]
    b       marked_read_loaded_\el
3:  ldrh    w0, [x0]
    b       marked_read_loaded_\el
1:  ldrb    w0, [x0]
marked_read_loaded_\el:
    // The load is complete after this, and its error, if any, is here.
    dsb     sy
    isb
    mrs     x12, isr_el1
    tbz     x12, #8, 2f
    orr     x3, x3, #2
    msr     daifclr, #4
    isb
    msr     daifset, #4
2:  msr     vbar_\el, x10
    isb
    msr     daif, x9
    stp     x0, x3, [x2]
    stp     x4, x5, [x2, #16]
    ret
.endm
    MARKED_READ el1
    MARKED_READ el2
"#
);

extern "C" {
    fn marked_read_el1(address: u64, width: u64, outcome: *mut Outcome);
    fn marked_read_el2(address: u64, width: u64, outcome: *mut Outcome);
}

/// # Safety
/// As for [`read`]; a width of 0 reads nothing.
unsafe fn run(address: u64, width: u64) -> Outcome {
    let mut outcome = Outcome::default();
    // UEFI runs at either level, the kernel after it at EL1.
    if interrupts::current_el() == 2 {
        unsafe { marked_read_el2(address, width, &mut outcome) };
    } else {
        unsafe { marked_read_el1(address, width, &mut outcome) };
    }
    outcome
}

/// Load one register. A value comes back only if the load did not fault and
/// left no abort behind.
///
/// # Safety
/// The address must be a device register, mapped and aligned, and reading it
/// must have no side effect. Whether it answers need not be known.
#[inline(never)]
pub unsafe fn read(address: u64, width: Width) -> Result<u32, NoAnswer> {
    let Outcome {
        value,
        flags,
        syndrome,
        address,
    } = unsafe { run(address, width as u64) };
    if flags & 1 != 0 {
        Err(NoAnswer::Fault { syndrome, address })
    } else if flags & 2 != 0 {
        Err(NoAnswer::Abort { syndrome })
    } else {
        Ok(value as u32)
    }
}

/// Take an abort that is pending already, and return its syndrome. So that
/// the next [`read`] is not blamed for it.
pub fn take_pending() -> Option<u64> {
    // SAFETY: reads no address.
    let outcome = unsafe { run(0, 0) };
    (outcome.flags & 2 != 0).then_some(outcome.syndrome)
}

/// Whether an abort is pending. None is taken.
pub fn is_pending() -> bool {
    let isr: u64;
    // SAFETY: reading this register has no side effects.
    unsafe { asm!("mrs {}, isr_el1", out(reg) isr, options(nomem, nostack, preserves_flags)) };
    isr & 1 << 8 != 0
}
