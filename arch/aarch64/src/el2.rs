// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! EL2 register values for dropping to EL1.
//!
//! There are two ways in: [`crate::boot`] enters on bare metal with the MMU
//! off, and `uefi_el1` enters from UEFI with the MMU on. Both leave EL2 with
//! the values below.

use core::sync::atomic::AtomicU64;

/// HCR_EL2: RW bit (bit 31) — EL1 executes in AArch64 mode.
pub const HCR_EL2_RW: u64 = 1 << 31;

/// SPSR_EL2 for returning to EL1h with DAIF masked.
/// EL1h (M[3:0] = 0b0101 = 5) + DAIF masked (bits 9:6 = 0b1111).
/// 0b1111_0000_0101 = 0x3C5
pub const SPSR_EL2_EL1H_DAIF: u64 = 0x3C5;

/// `CNTHCTL_EL2`: `EL1PCTEN` (bit 0) and `EL1PCEN` (bit 1) — EL1 may read
/// the physical counter and use the physical timer without trapping.
pub const CNTHCTL_EL2_EL1_ACCESS: u64 = 0b11;

/// `CPTR_EL2` with no traps: the reserved-as-one bits (13:12 and 9:0) set
/// and `TFP` (bit 10), `TTA` (bit 20) and `TCPAC` (bit 31) clear.
pub const CPTR_EL2_NO_TRAPS: u64 = 0x33FF;

/// `ICC_SRE_EL2.SRE` (bit 0): use the system-register interface.
pub const ICC_SRE_EL2_SRE: u64 = 1 << 0;
/// `ICC_SRE_EL2.Enable` (bit 3): EL1 may use `ICC_SRE_EL1`.
pub const ICC_SRE_EL2_ENABLE: u64 = 1 << 3;

/// The part of `MDCR_EL2` that is kept: `HPMN` (bits 4:0), the number of
/// performance counters EL1 may use. Every other bit is a trap or a
/// control this kernel wants off, `TDE` (bit 8) in particular: with it
/// set a `brk` at EL1 is taken to EL2.
pub const MDCR_EL2_KEEP: u64 = 0x1F;

/// `CPACR_EL1.FPEN = 0b11` (bits 21:20): FP/SIMD instructions do not trap
/// at EL1 or EL0.
///
/// The reset value is not defined and is zero on QEMU and KVM, where the
/// first FP instruction then traps. The exception entry code saves the
/// SIMD registers, so this has to be set before the vectors are installed.
pub const CPACR_EL1_FPEN: u64 = 0b11 << 20;

/// The exception level the kernel was entered at, for the boot log.
/// Written once: by `_start` after it has cleared BSS, or by `efi_main`.
pub static BOOT_ENTRY_EL: AtomicU64 = AtomicU64::new(0);

// `_start` takes these values as operands, so the assembly cannot drift
// from them. Checked at build time because this crate's unit tests are
// not run in CI (see `ci/test-matrix.toml`).
const _: () = assert!(CNTHCTL_EL2_EL1_ACCESS == 0x3);
// TFP (bit 10), TTA (bit 20) and TCPAC (bit 31) must be clear.
const _: () = assert!(CPTR_EL2_NO_TRAPS & ((1 << 10) | (1 << 20) | (1 << 31)) == 0);
const _: () = assert!(CPTR_EL2_NO_TRAPS == 0x33FF);
const _: () = assert!(ICC_SRE_EL2_SRE | ICC_SRE_EL2_ENABLE == 0x9);
// TDE (bit 8), TDA (bit 9), TDOSA (bit 10) and TDRA (bit 11) are dropped.
const _: () = assert!(MDCR_EL2_KEEP & 0xF00 == 0);
const _: () = assert!(CPACR_EL1_FPEN == 0x30_0000);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hcr_el2_rw_bit() {
        // RW bit is bit 31 of HCR_EL2
        assert_eq!(HCR_EL2_RW, 1 << 31);
        assert_eq!(HCR_EL2_RW, 0x80000000);
    }

    #[test]
    fn test_spsr_el2_value() {
        // EL1h = M[3:0] = 5, DAIF masked = bits [9:6] all set
        assert_eq!(SPSR_EL2_EL1H_DAIF, 0x3C5);
        // M field (bits 3:0): 0b0101 = 5 (EL1h)
        assert_eq!(SPSR_EL2_EL1H_DAIF & 0xF, 5);
        // DAIF mask (bits 9:6): all set = 0b1111 << 6 = 0x3C0
        assert_eq!(SPSR_EL2_EL1H_DAIF & 0x3C0, 0x3C0);
    }
}
