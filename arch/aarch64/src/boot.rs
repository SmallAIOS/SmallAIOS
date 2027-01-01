// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! AArch64 boot entry point.
//!
//! This module provides the `_start` entry point that:
//! 1. Parks secondary cores (only core 0 proceeds)
//! 2. Detects current EL and drops from EL2 to EL1 if needed
//! 3. Enables FP/SIMD at EL1
//! 4. Clears BSS
//! 5. Sets up the stack
//! 6. Calls kernel_main with the DTB pointer (x0 from firmware)
//!
//! On Tegra X1, U-Boot/ATF may hand off at EL2, so the EL2→EL1
//! transition is necessary. On QEMU virt, firmware typically starts at EL1.
//!
//! # What EL2 has to set up for EL1
//!
//! EL2 can trap or redirect a number of things EL1 does. These registers
//! have no defined value at reset, so a kernel that enters at EL2 and
//! drops to EL1 has to set each one it depends on:
//!
//! | Register | Value | Without it |
//! |----------|-------|------------|
//! | `HCR_EL2` | `RW` only | EL1 would not be AArch64; interrupts stay routed to EL1 |
//! | `CNTHCTL_EL2` | `EL1PCTEN \| EL1PCEN` | reading the physical counter at EL1 traps to EL2 |
//! | `CNTVOFF_EL2` | 0 | the virtual counter runs at an arbitrary offset from the physical one |
//! | `CPTR_EL2` | no traps | FP/SIMD use at EL1 traps to EL2 |
//! | `VPIDR_EL2`, `VMPIDR_EL2` | the real `MIDR`/`MPIDR` | EL1 reads arbitrary CPU and core IDs |
//! | `MDCR_EL2` | trap bits clear | a `brk` or debug-register access at EL1 goes to EL2 |
//! | `ICC_SRE_EL2` | `SRE \| Enable` | EL1 cannot use the GICv3 system registers |
//!
//! Nothing runs at EL2 afterwards, so a trap to EL2 would be a silent hang.
//! QEMU's reset values happen to be harmless for all of these, so the
//! QEMU run that enters at EL2 shows this sequence does no harm; it cannot
//! show that each write is needed. Real hardware is not obliged to reset
//! to the same values.
//!
//! `ICC_SRE_EL2` is written only in builds for a GICv3 platform, and then
//! only if the CPU reports the system-register interface. On a board with
//! EL3 firmware that has not opened it (`ICC_SRE_EL3.Enable = 0`) the
//! access would trap to EL3. The Jetson Nano build (GICv2) leaves the
//! register alone for that reason.

use core::arch::naked_asm;

use crate::el2::{
    BOOT_ENTRY_EL, CNTHCTL_EL2_EL1_ACCESS, CPACR_EL1_FPEN, CPTR_EL2_NO_TRAPS, ICC_SRE_EL2_ENABLE,
    ICC_SRE_EL2_SRE, MDCR_EL2_KEEP,
};

extern "C" {
    static __bss_start: u8;
    static __bss_end: u8;
    static __stack_top: u8;
}

/// Entry point: jumped to by firmware/U-Boot/QEMU.
///
/// On entry:
///   - x0 = physical address of DTB (device tree blob)
///   - CPU may be in EL1 or EL2, depending on firmware
///   - MMU is off, caches may be off
///
/// # Safety
/// Must be called exactly once by the bootloader as the kernel entry point.
#[unsafe(naked)]
#[no_mangle]
#[link_section = ".text.boot"]
pub unsafe extern "C" fn _start() -> ! {
    naked_asm!(
        // Save DTB pointer (x0) — we'll pass it to kernel_main
        "mov x19, x0",
        // Park secondary cores: only core 0 (MPIDR_EL1 Aff0 == 0) proceeds
        "mrs x1, mpidr_el1",
        "and x1, x1, #0xFF",
        "cbnz x1, 5f",
        // ── EL2 → EL1 transition (if needed) ────────────────────────
        // Read CurrentEL: bits [3:2] give the EL
        "mrs x0, CurrentEL",
        "lsr x0, x0, #2",
        // Remember the entry EL for the boot log (x20 survives to the end)
        "mov x20, x0",
        "cmp x0, #2",
        "b.ne 1f",
        // We are at EL2 — configure and drop to EL1
        // HCR_EL2: set RW bit so EL1 executes in AArch64 mode
        "mov x0, #(1 << 31)",
        "msr hcr_el2, x0",
        // CNTHCTL_EL2: EL1 may use the physical counter and timer
        "mov x0, #{cnthctl}",
        "msr cnthctl_el2, x0",
        // CNTVOFF_EL2: virtual counter = physical counter
        "msr cntvoff_el2, xzr",
        // CPTR_EL2: no FP/SIMD, trace or CPACR traps to EL2
        "mov x0, #{cptr}",
        "msr cptr_el2, x0",
        // VPIDR_EL2 / VMPIDR_EL2: EL1 reads the real CPU and core IDs
        "mrs x0, midr_el1",
        "msr vpidr_el2, x0",
        "mrs x0, mpidr_el1",
        "msr vmpidr_el2, x0",
        // MDCR_EL2: no debug traps to EL2 (keep HPMN)
        "mrs x0, mdcr_el2",
        "and x0, x0, #{mdcr_keep}",
        "msr mdcr_el2, x0",
        // ICC_SRE_EL2 (S3_4_C12_C9_5): open the GICv3 system registers to
        // EL1. GICv3 platforms only, and only on a CPU that has them
        // (ID_AA64PFR0_EL1.GIC != 0); elsewhere the register does not
        // exist. See the module docs for the EL3 caveat.
        ".if {gicv3}",
        "mrs x0, id_aa64pfr0_el1",
        "ubfx x0, x0, #24, #4",
        "cbz x0, 6f",
        "mrs x0, S3_4_C12_C9_5",
        "orr x0, x0, #{sre}",
        "orr x0, x0, #{sre_enable}",
        "msr S3_4_C12_C9_5, x0",
        "isb",
        "6:",
        ".endif",
        // SCTLR_EL1: reset value (MMU/caches disabled)
        "mov x0, xzr",
        "msr sctlr_el1, x0",
        // SPSR_EL2: return to EL1h with DAIF masked
        "mov x0, #0x3C5",
        "msr spsr_el2, x0",
        // ELR_EL2: return address = label 1 (EL1 entry)
        "adr x0, 1f",
        "msr elr_el2, x0",
        // Perform the EL2 → EL1 transition
        "eret",
        // ── EL1 entry point ──────────────────────────────────────────
        "1:",
        // CPACR_EL1.FPEN = 0b11: FP/SIMD usable at EL1
        "mov x0, #{fpen}",
        "msr cpacr_el1, x0",
        "isb",
        // Clear BSS
        "adrp x0, __bss_start",
        "add x0, x0, :lo12:__bss_start",
        "adrp x1, __bss_end",
        "add x1, x1, :lo12:__bss_end",
        "2:",
        "cmp x0, x1",
        "b.ge 3f",
        "str xzr, [x0], #8",
        "b 2b",
        "3:",
        // Set up stack (aligned to 16 bytes)
        "adrp x0, __stack_top",
        "add x0, x0, :lo12:__stack_top",
        "and x0, x0, #-16",
        "mov sp, x0",
        // Record the entry EL (after the BSS clear, which would erase it)
        "adrp x0, {entry_el}",
        "add x0, x0, :lo12:{entry_el}",
        "str x20, [x0]",
        // Pass DTB pointer as first argument
        "mov x0, x19",
        // Call Rust kernel_main
        "bl kernel_main",
        // Secondary core parking loop
        "5:",
        "wfi",
        "b 5b",
        entry_el = sym BOOT_ENTRY_EL,
        cnthctl = const CNTHCTL_EL2_EL1_ACCESS,
        cptr = const CPTR_EL2_NO_TRAPS,
        mdcr_keep = const MDCR_EL2_KEEP,
        sre = const ICC_SRE_EL2_SRE,
        sre_enable = const ICC_SRE_EL2_ENABLE,
        fpen = const CPACR_EL1_FPEN,
        gicv3 = const cfg!(any(feature = "qemu-virt", feature = "tegra234")) as u32,
    )
}
