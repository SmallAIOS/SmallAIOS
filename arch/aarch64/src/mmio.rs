// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Ask the MMU about an address before using it as a device register.

#![cfg(target_os = "uefi")]

use core::arch::asm;

/// How the MMU would translate a write, as `PAR_EL1` reports it. Makes no
/// access, so it cannot fault.
pub(crate) fn translate(va: u64) -> u64 {
    let par: u64;
    // SAFETY: address translation instructions only write PAR_EL1. The EL2
    // form is used only at EL2, where it is defined.
    unsafe {
        if crate::interrupts::current_el() == 2 {
            asm!("at s1e2w, {}", in(reg) va, options(nostack, preserves_flags));
        } else {
            asm!("at s1e1w, {}", in(reg) va, options(nostack, preserves_flags));
        }
        asm!("isb", "mrs {}, par_el1", out(reg) par, options(nostack, preserves_flags));
    }
    par
}

const PAGE: u64 = 0x000F_FFFF_FFFF_F000;

/// Whether `par` says `va` is mapped at its own address as Device memory.
pub(crate) const fn is_device(par: u64, va: u64) -> bool {
    par & 1 == 0 && par & PAGE == va & PAGE && par >> 60 == 0
}

const _: () = {
    const PWM3: u64 = 0x032A_0000;
    assert!(is_device(PWM3, PWM3));
    assert!(is_device(0x0400_0000_0243_D000, 0x0243_D098));
    assert!(!is_device(0x032A_0001, PWM3)); // faults
    assert!(!is_device(0x032B_0000, PWM3)); // elsewhere
    assert!(!is_device(0xFF00_0000_032A_0000, PWM3)); // cached
    assert!(!is_device(0x4400_0000_032A_0000, PWM3)); // normal
};

/// Whether the page can be used as device registers, or why not.
pub(crate) fn check_device_page(va: u64) -> Result<(), &'static str> {
    let par = translate(va);
    if is_device(par, va) {
        Ok(())
    } else if par & 1 != 0 {
        Err("not mapped for writing")
    } else if par & PAGE != va & PAGE {
        Err("mapped to another address")
    } else {
        Err("not device memory")
    }
}
