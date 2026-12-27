// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! GICv3 interrupt controller driver.
//!
//! Used by the GICv3 platforms — QEMU `virt` (`qemu-virt`) and the
//! NVIDIA Jetson Orin family / Tegra234 (`tegra234`). The GICv2 driver
//! for Tegra X1 lives in the sibling [`crate::gicv2`] module.
//!
//! GICv3 differs from GICv2 in two ways this driver cares about:
//! - **No memory-mapped CPU interface.** The GICC MMIO frame is replaced
//!   by the `ICC_*_EL1` system registers (SRE/PMR/IGRPEN1/IAR1/EOIR1/
//!   SGI1R). They are addressed here by their raw `S3_0_C12_*`
//!   encodings (named in comments) so this compiles on the pinned
//!   nightly without relying on assembler register aliases.
//! - **Per-CPU redistributor.** SGI/PPI configuration (enable, priority)
//!   moves out of the distributor into the GICR SGI frame; the
//!   redistributor must be woken (clear `GICR_WAKER.ProcessorSleep`,
//!   wait for `ChildrenAsleep == 0`) before its banked interrupts work.
//!
//! Affinity-routed SPIs (INTID >= 32) are still configured in the
//! distributor. LPI/ITS are out of scope for Phase 2 (no MSI-capable
//! peripherals are exercised on the Orin bring-up path).
//!
//! Interrupt layout (shared with GICv2):
//! - SGI 0-15:  Software Generated Interrupts (IPI)
//! - PPI 16-31: Private Peripheral Interrupts (virtual timer = INTID 27,
//!   physical timer = INTID 30)
//! - SPI 32+:   Shared Peripheral Interrupts (I/O devices)
//!
//! These sequences were first written inline in `interrupts.rs` and
//! moved here by OpenSpec `unikernel-orin-bringup-v1` task 2.13 so that
//! `tegra234` shares them. Nothing called them until task 2.15 wired up
//! the scheduler tick, and three things had to be added for that:
//!
//! - **The interrupt group** (`init_gicr`). Seen under QEMU: without it
//!   the timer interrupt is pending in the redistributor and never
//!   reaches the CPU.
//! - **Detection** ([`sysreg_interface_present`]). QEMU's default `virt`
//!   machine has a GICv2, where the `ICC_*` registers do not exist.
//! - **A synchronisation after `ICC_SRE_EL1`** (`init_icc`). Required by
//!   the architecture. QEMU does not need it; hardware may.

use core::arch::asm;

use crate::platform;

const GICD_BASE: usize = platform::GICD_BASE;
const GICR_BASE: usize = platform::GICR_BASE;

// ─── Distributor (GICD) registers ────────────────────────────────────────────

const GICD_CTLR: usize = 0x000;
const GICD_TYPER: usize = 0x004;
const GICD_IIDR: usize = 0x008;
const GICD_ISENABLER: usize = 0x100;
const GICD_ICENABLER: usize = 0x180;
// SPI priority (`GICD_IPRIORITYR`) is intentionally not configured: no
// SPIs are exercised in Phase 2 (LPI/ITS/MSI out of scope), and the
// timer PPI's priority is set in the redistributor (see `init_gicr`).

// `GICD_CTLR` bits. Which bit does what depends on the view. With one
// security state (QEMU): EnableGrp0 (0), EnableGrp1 (1), ARE (4). The
// non-secure view on hardware with two: EnableGrp1 (0, reserved once ARE_NS
// is set), EnableGrp1A (1), ARE_NS (4). The same values suit both.
/// Affinity routing on, every group off.
const GICD_CTLR_ARE: u32 = 1 << 4;
/// Affinity routing on, groups enabled.
const GICD_CTLR_ENABLE_ARE: u32 = (1 << 0) | (1 << 1) | GICD_CTLR_ARE;
/// `GICD_CTLR.RWP` (bit 31): a write that disables something is still
/// taking effect.
const GICD_CTLR_RWP: u32 = 1 << 31;

// ─── Redistributor (GICR) registers ──────────────────────────────────────────
//
// Offsets are from the start of this CPU's redistributor frame. The SGI
// frame (ISENABLER0 / IPRIORITYR / ICENABLER0) sits at +0x10000; WAKER
// lives in the RD_base frame at +0x0014.

const GICR_CTLR: usize = 0x0000;
/// `GICR_CTLR.RWP` (bit 3): as `GICD_CTLR.RWP`, for this redistributor.
const GICR_CTLR_RWP: u32 = 1 << 3;
const GICR_TYPER: usize = 0x0008;
const GICR_WAKER: usize = 0x0014;
const GICR_IGROUPR0: usize = 0x10080;
const GICR_ISENABLER0: usize = 0x10100;
const GICR_ICENABLER0: usize = 0x10180;
const GICR_ISPENDR0: usize = 0x10200;
const GICR_ICPENDR0: usize = 0x10280;
const GICR_ICACTIVER0: usize = 0x10380;
const GICR_IPRIORITYR0: usize = 0x10400;
/// Trigger mode of INTID 16-31, two bits each. The upper one means edge.
const GICR_ICFGR1: usize = 0x10C04;

/// Priority given to the tick timer. Lower numbers are more urgent; this
/// is well inside the range `ICC_PMR_EL1 = 0xFF` lets through.
const TIMER_PRIORITY: u8 = 0x20;

/// How many times to poll `GICR_WAKER` before giving up. A redistributor
/// that is going to wake does so within a few reads.
const WAKER_POLL_LIMIT: u32 = 1_000_000;

/// How many times to poll a register-write-pending bit. The wait is a
/// courtesy to the hardware, not a condition for carrying on: if the bit
/// never clears the driver continues, exactly as it did before the wait
/// existed.
const RWP_POLL_LIMIT: u32 = 100_000;

// `GICR_WAKER` bits: ProcessorSleep (1), ChildrenAsleep (2).
const GICR_WAKER_PROCESSOR_SLEEP: u32 = 1 << 1;
const GICR_WAKER_CHILDREN_ASLEEP: u32 = 1 << 2;

// ─── MMIO helpers ────────────────────────────────────────────────────────────

unsafe fn gicd_read(offset: usize) -> u32 {
    let ptr = (GICD_BASE + offset) as *const u32;
    core::ptr::read_volatile(ptr)
}

unsafe fn gicd_write(offset: usize, value: u32) {
    let ptr = (GICD_BASE + offset) as *mut u32;
    core::ptr::write_volatile(ptr, value);
}

unsafe fn gicr_read(offset: usize) -> u32 {
    let ptr = (GICR_BASE + offset) as *const u32;
    core::ptr::read_volatile(ptr)
}

unsafe fn gicr_write(offset: usize, value: u32) {
    let ptr = (GICR_BASE + offset) as *mut u32;
    core::ptr::write_volatile(ptr, value);
}

// ─── Distributor ─────────────────────────────────────────────────────────────

/// Initialize the GICv3 distributor.
///
/// Turns every interrupt group off with affinity routing on, then turns the
/// groups on. SPI enable/priority is done per-IRQ via [`enable_irq`];
/// SGI/PPI live in the redistributor (see [`init_gicr`]).
///
/// Affinity routing is never switched off on the way. Changing it while a
/// group is enabled is unpredictable, and firmware may have left either on.
///
/// # Safety
/// Must be called once on the boot CPU, with GICD mapped, before
/// enabling interrupts.
pub unsafe fn init_gicd() {
    gicd_write(GICD_CTLR, GICD_CTLR_ARE);
    // The architecture asks software to let a disable finish before it
    // writes the register again. QEMU finishes at once; hardware may not.
    wait_distributor_write();
    gicd_write(GICD_CTLR, GICD_CTLR_ENABLE_ARE);
    wait_distributor_write();
}

fn wait_distributor_write() {
    let mut polls = 0;
    while unsafe { gicd_read(GICD_CTLR) } & GICD_CTLR_RWP != 0 && polls < RWP_POLL_LIMIT {
        polls += 1;
        core::hint::spin_loop();
    }
}

fn wait_redistributor_write() {
    let mut polls = 0;
    while unsafe { gicr_read(GICR_CTLR) } & GICR_CTLR_RWP != 0 && polls < RWP_POLL_LIMIT {
        polls += 1;
        core::hint::spin_loop();
    }
}

// ─── Errors ──────────────────────────────────────────────────────────────────

/// Why GICv3 bring-up stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GicError {
    /// The redistributor frame at `GICR_BASE` belongs to another CPU.
    RedistributorMismatch,
    /// The redistributor did not leave its sleep state.
    RedistributorAsleep,
    /// The interrupt would not enable. Either it does not exist or secure
    /// firmware has kept it for itself: writes to such an interrupt are
    /// ignored and it reads as zero.
    PpiNotOwned,
    /// `ICC_SRE_EL1.SRE` would not stay set: a higher exception level has
    /// not opened the system-register interface to EL1.
    SystemRegistersRefused,
}

impl GicError {
    /// One word for the boot log.
    pub const fn name(self) -> &'static str {
        match self {
            Self::RedistributorMismatch => "redistributor-mismatch",
            Self::RedistributorAsleep => "redistributor-asleep",
            Self::PpiNotOwned => "ppi-secure-or-missing",
            Self::SystemRegistersRefused => "system-registers-refused",
        }
    }
}

// ─── Detection ───────────────────────────────────────────────────────────────

/// Whether `ID_AA64PFR0_EL1` says the CPU has the GICv3 system-register
/// interface (the `GIC` field, bits 27:24, is non-zero).
pub const fn pfr0_has_gic_sysregs(id_aa64pfr0: u64) -> bool {
    (id_aa64pfr0 >> 24) & 0xF != 0
}

// Checked at build time: this crate's unit tests are not run in CI.
const _: () = assert!(!pfr0_has_gic_sysregs(0) && pfr0_has_gic_sysregs(1 << 24));
// Neighbouring fields (AdvSIMD at 23:20, RAS at 31:28) do not count.
const _: () = assert!(pfr0_has_gic_sysregs(3 << 24) && !pfr0_has_gic_sysregs(0xF0F0_0000));

/// Whether this CPU has the GICv3 `ICC_*_EL1` system registers.
///
/// Without them every `ICC_*` access below is an undefined instruction.
/// QEMU's `virt` machine has a GICv2 unless it is started with
/// `gic-version=3`, and the kernel must still boot there.
pub fn sysreg_interface_present() -> bool {
    let pfr0: u64;
    unsafe {
        asm!("mrs {}, id_aa64pfr0_el1", out(reg) pfr0, options(nomem, nostack));
    }
    pfr0_has_gic_sysregs(pfr0)
}

// ─── Redistributor ───────────────────────────────────────────────────────────

/// The affinity value `GICR_TYPER[63:32]` holds for the CPU whose
/// `MPIDR_EL1` is `mpidr`: Aff3 in bits 31:24, then Aff2, Aff1, Aff0.
pub const fn mpidr_to_typer_affinity(mpidr: u64) -> u32 {
    let aff3 = (mpidr >> 32) & 0xFF;
    ((aff3 << 24) | (mpidr & 0x00FF_FFFF)) as u32
}

const _: () = assert!(mpidr_to_typer_affinity(0x8000_0000) == 0);
const _: () = assert!(mpidr_to_typer_affinity(0x8000_0103) == 0x0000_0103);
const _: () = assert!(mpidr_to_typer_affinity(0x0000_0002_8101_0200) == 0x0201_0200);

/// Whether the redistributor frame at `GICR_BASE` is this CPU's.
///
/// Each CPU has its own frame, laid out one after another. The driver
/// only knows the first. That is the boot CPU's on QEMU; on other
/// hardware this check catches the case where it is not.
fn redistributor_is_ours() -> bool {
    let mpidr: u64;
    unsafe {
        asm!("mrs {}, mpidr_el1", out(reg) mpidr, options(nomem, nostack));
    }
    // GICR_TYPER is 64 bits wide; the affinity is its upper word.
    let affinity = unsafe { gicr_read(GICR_TYPER + 4) };
    affinity == mpidr_to_typer_affinity(mpidr)
}

/// Initialize this CPU's GICv3 redistributor and enable one PPI.
///
/// Wakes the redistributor (clears `ProcessorSleep`, waits for
/// `ChildrenAsleep` to clear), disables every private interrupt and drops
/// whatever firmware left pending or active, then puts `ppi` in interrupt
/// Group 1, gives it priority [`TIMER_PRIORITY`] and enables it.
///
/// On hardware with two security states the wake and group registers
/// belong to secure firmware: they read as zero here and ignore writes.
/// Whether the interrupt is ours therefore only shows in the enable bit,
/// which is read back.
///
/// # Safety
/// Must be called on each CPU after [`init_gicd`], with GICR mapped.
/// `ppi` must be a private interrupt (INTID 16-31).
pub unsafe fn init_gicr(ppi: u32) -> Result<(), GicError> {
    if !redistributor_is_ours() {
        return Err(GicError::RedistributorMismatch);
    }

    let waker = gicr_read(GICR_WAKER);
    gicr_write(GICR_WAKER, waker & !GICR_WAKER_PROCESSOR_SLEEP);
    let mut polls = 0;
    while gicr_read(GICR_WAKER) & GICR_WAKER_CHILDREN_ASLEEP != 0 {
        polls += 1;
        if polls >= WAKER_POLL_LIMIT {
            return Err(GicError::RedistributorAsleep);
        }
        core::hint::spin_loop();
    }

    gicr_write(GICR_ICENABLER0, u32::MAX);
    wait_redistributor_write();
    gicr_write(GICR_ICACTIVER0, u32::MAX);
    gicr_write(GICR_ICPENDR0, u32::MAX);

    // Interrupts reset into Group 0 on QEMU. Group 0 is signalled as FIQ
    // and is not acknowledged through `ICC_IAR1_EL1`, and `init_icc`
    // enables Group 1 only, so without this the PPI never arrives.
    let group = gicr_read(GICR_IGROUPR0);
    gicr_write(GICR_IGROUPR0, group | (1 << ppi));

    // PPIs are INTID < 32 → banked in the redistributor SGI frame.
    let prio_offset = GICR_IPRIORITYR0 + (ppi as usize);
    let ptr = (GICR_BASE + prio_offset) as *mut u8;
    core::ptr::write_volatile(ptr, TIMER_PRIORITY);
    // The timers hold their line up until they are served: level-sensitive.
    let edge = 1 << ((ppi - 16) * 2 + 1);
    gicr_write(GICR_ICFGR1, gicr_read(GICR_ICFGR1) & !edge);

    gicr_write(GICR_ISENABLER0, 1 << ppi);
    let enabled = gicr_read(GICR_ISENABLER0) & (1 << ppi) != 0;
    asm!("dsb sy", options(nostack, preserves_flags));
    if enabled {
        Ok(())
    } else {
        Err(GicError::PpiNotOwned)
    }
}

/// Registers worth seeing before anything is changed.
pub struct Snapshot {
    pub gicd_ctlr: u32,
    pub gicd_typer: u32,
    pub gicd_iidr: u32,
}

/// Read the distributor's identification registers.
///
/// # Safety
/// GICD must be mapped as device memory.
pub unsafe fn distributor_snapshot() -> Snapshot {
    Snapshot {
        gicd_ctlr: gicd_read(GICD_CTLR),
        gicd_typer: gicd_read(GICD_TYPER),
        gicd_iidr: gicd_read(GICD_IIDR),
    }
}

/// Which of the private interrupts in `mask` this security state may
/// enable. Tries each one and leaves them all disabled.
///
/// # Safety
/// GICR must be mapped as device memory, and interrupts masked.
pub unsafe fn probe_ppi_ownership(mask: u32) -> u32 {
    gicr_write(GICR_ISENABLER0, mask);
    let owned = gicr_read(GICR_ISENABLER0) & mask;
    gicr_write(GICR_ICENABLER0, mask);
    wait_redistributor_write();
    owned
}

/// `GICR_TYPER` of the first redistributor frame.
///
/// # Safety
/// GICR must be mapped as device memory.
pub unsafe fn redistributor_typer() -> u64 {
    (gicr_read(GICR_TYPER) as u64) | (gicr_read(GICR_TYPER + 4) as u64) << 32
}

/// Whether `ppi` is pending in this CPU's redistributor. For diagnosing
/// an interrupt that does not arrive.
pub fn ppi_pending(ppi: u32) -> bool {
    unsafe { gicr_read(GICR_ISPENDR0) & (1 << ppi) != 0 }
}

// ─── CPU interface (ICC system registers) ────────────────────────────────────
//
// System-register encodings (AArch64, GICv3):
//   ICC_SRE_EL1    = S3_0_C12_C12_5   (System Register Enable)
//   ICC_CTLR_EL1   = S3_0_C12_C12_4   (Control: EOImode)
//   ICC_PMR_EL1    = S3_0_C4_C6_0     (Priority Mask)
//   ICC_IGRPEN1_EL1= S3_0_C12_C12_7   (Group 1 enable)
//   ICC_BPR1_EL1   = S3_0_C12_C12_3   (Binary Point, Group 1)
//   ICC_IAR1_EL1   = S3_0_C12_C12_0   (Interrupt Acknowledge, Group 1)
//   ICC_EOIR1_EL1  = S3_0_C12_C12_1   (End Of Interrupt, Group 1)
//   ICC_AP1R0_EL1  = S3_0_C12_C9_0    (Active Priorities, Group 1)
//   ICC_SGI1R_EL1  = S3_0_C12_C11_5   (SGI Group 1 generate)

/// Initialize the GICv3 CPU interface for this core.
///
/// Enables the system-register interface (`ICC_SRE_EL1.SRE`), accepts
/// all priorities (`ICC_PMR_EL1 = 0xFF`), sets the Group 1 binary point
/// to 0 (no sub-priority grouping), makes one write to `ICC_EOIR1_EL1`
/// both drop the priority and deactivate the interrupt
/// (`ICC_CTLR_EL1.EOImode = 0`), forgets any interrupt firmware left half
/// handled (`ICC_AP1R0_EL1 = 0`), and enables Group 1 interrupts
/// (`ICC_IGRPEN1_EL1 = 1`).
///
/// # Safety
/// Must be called at EL1 on a CPU where [`sysreg_interface_present`] is
/// true. Whatever runs above EL1 must have opened the interface
/// (`ICC_SRE_EL2.Enable`); `_start` does when it enters at EL2.
pub unsafe fn init_icc() -> Result<(), GicError> {
    let icc_sre: u64;
    asm!("mrs {}, S3_0_C12_C12_5", out(reg) icc_sre, options(nomem, nostack));
    asm!("msr S3_0_C12_C12_5, {}", in(reg) icc_sre | 1, options(nomem, nostack));
    // The other ICC_* registers are undefined until this write has
    // taken effect, which is only guaranteed after a synchronisation.
    asm!("isb", options(nomem, nostack));
    let readback: u64;
    asm!("mrs {}, S3_0_C12_C12_5", out(reg) readback, options(nomem, nostack));
    if readback & 1 == 0 {
        return Err(GicError::SystemRegistersRefused);
    }

    asm!("msr S3_0_C4_C6_0, {}", in(reg) 0xFFu64, options(nomem, nostack));
    asm!("msr S3_0_C12_C12_3, {}", in(reg) 0u64, options(nomem, nostack));
    let ctlr: u64;
    asm!("mrs {}, S3_0_C12_C12_4", out(reg) ctlr, options(nomem, nostack));
    asm!("msr S3_0_C12_C12_4, {}", in(reg) ctlr & !ICC_CTLR_EOIMODE, options(nomem, nostack));
    asm!("msr S3_0_C12_C9_0, xzr", options(nomem, nostack));
    asm!("isb", options(nomem, nostack));
    asm!("msr S3_0_C12_C12_7, {}", in(reg) 1u64, options(nomem, nostack));
    asm!("isb", options(nomem, nostack));
    Ok(())
}

/// `ICC_CTLR_EL1.EOImode`: when set, deactivation needs a separate write
/// to `ICC_DIR_EL1`. The driver wants it clear.
const ICC_CTLR_EOIMODE: u64 = 1 << 1;

/// INTIDs 1020-1023 are not interrupts. `ICC_IAR1_EL1` returns one when
/// nothing is pending for this group (1023, "spurious") and in three
/// cases that only arise with security extensions. They must not be
/// written back to `ICC_EOIR1_EL1`.
pub const fn is_special_intid(intid: u32) -> bool {
    intid >= 1020 && intid <= 1023
}

/// The INTID in a value read from `ICC_IAR1_EL1` (bits 23:0).
pub const fn iar_intid(iar: u32) -> u32 {
    iar & 0x00FF_FFFF
}

const _: () = assert!(!is_special_intid(27) && !is_special_intid(1019));
const _: () = assert!(is_special_intid(1020) && is_special_intid(1023));
const _: () = assert!(!is_special_intid(1024) && iar_intid(0xFF00_001B) == 27);

/// Acknowledge the highest-priority pending Group 1 interrupt.
///
/// Reads `ICC_IAR1_EL1`; the low 24 bits are the INTID. A value of
/// 1023 (`0x3FF`) indicates a spurious interrupt.
pub fn icc_iar() -> u32 {
    let irq: u64;
    unsafe {
        asm!("mrs {}, S3_0_C12_C12_0", out(reg) irq, options(nomem, nostack));
        // The acknowledge has to reach the interrupt controller before the
        // handler touches the device. QEMU does not need this.
        asm!("dsb sy", options(nostack, preserves_flags));
    }
    irq as u32
}

/// Signal end-of-interrupt for `irq` by writing `ICC_EOIR1_EL1`.
pub fn icc_eoir(irq: u32) {
    unsafe {
        asm!("msr S3_0_C12_C12_1, {}", in(reg) irq as u64, options(nomem, nostack));
    }
}

// ─── SPI enable / disable ────────────────────────────────────────────────────

/// Compute the `(byte offset, bit mask)` into the 32-bit-per-register
/// `ISENABLER`/`ICENABLER` banks for `irq_id`.
///
/// Each register covers 32 interrupts: IRQ 0-31 → offset 0, IRQ 32-63 →
/// offset 4, etc. Identical layout to GICv2 (see `crate::gicv2`).
const fn isenabler_offset_and_bit(irq_id: u32) -> (usize, u32) {
    let reg_index = (irq_id / 32) as usize;
    let bit = irq_id % 32;
    (reg_index * 4, 1 << bit)
}

/// Enable interrupt `irq_id`.
///
/// SGI/PPI (INTID < 32) are banked per-CPU in the redistributor SGI
/// frame; SPI (INTID >= 32) live in the distributor.
pub fn enable_irq(irq_id: u32) {
    if irq_id < 32 {
        unsafe {
            gicr_write(GICR_ISENABLER0, 1 << irq_id);
        }
    } else {
        let (offset, bit) = isenabler_offset_and_bit(irq_id);
        unsafe {
            gicd_write(GICD_ISENABLER + offset, bit);
        }
    }
}

/// Disable interrupt `irq_id`. Mirrors [`enable_irq`]'s SGI/PPI vs SPI
/// redistributor/distributor split.
pub fn disable_irq(irq_id: u32) {
    if irq_id < 32 {
        unsafe {
            gicr_write(GICR_ICENABLER0, 1 << irq_id);
        }
        wait_redistributor_write();
    } else {
        let (offset, bit) = isenabler_offset_and_bit(irq_id);
        unsafe {
            gicd_write(GICD_ICENABLER + offset, bit);
        }
        wait_distributor_write();
    }
}

// ─── SGI (Software Generated Interrupt) ──────────────────────────────────────

/// Send a Software Generated Interrupt via `ICC_SGI1R_EL1`.
///
/// `target_list` is the GICv3 Aff0 target bitmap; `intid` is the SGI ID
/// (0-15). This routes to the current affinity (Aff3..1 = 0), which is
/// sufficient for the single-cluster Phase 2 bring-up.
///
/// # Safety
/// Must be called with the `ICC_*_EL1` system registers accessible.
pub unsafe fn send_sgi(target_list: u16, intid: u8) {
    let val: u64 = (target_list as u64) | ((intid as u64) << 24);
    asm!("msr S3_0_C12_C11_5, {}", in(reg) val, options(nomem, nostack));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interrupts::{TIMER_IRQ, VTIMER_IRQ};

    #[test]
    fn timer_ppis_are_banked_below_32() {
        // Both timer PPIs must be redistributor-banked INTIDs so
        // `enable_irq` and `init_gicr` address GICR, not GICD.
        assert!(TIMER_IRQ < 32);
        assert!((16..32).contains(&VTIMER_IRQ));
    }

    #[test]
    fn isenabler_irq30() {
        let (offset, bit) = isenabler_offset_and_bit(30);
        assert_eq!(offset, 0);
        assert_eq!(bit, 1 << 30);
    }

    #[test]
    fn isenabler_first_spi_irq32() {
        let (offset, bit) = isenabler_offset_and_bit(32);
        assert_eq!(offset, 4);
        assert_eq!(bit, 1 << 0);
    }

    #[test]
    fn isenabler_irq45() {
        let (offset, bit) = isenabler_offset_and_bit(45);
        assert_eq!(offset, 4);
        assert_eq!(bit, 1 << 13);
    }

    #[test]
    fn gicd_ctlr_enables_are_and_both_groups() {
        // EnableGrp0 | EnableGrp1NS | ARE_NS
        assert_eq!(GICD_CTLR_ENABLE_ARE, 0b1_0011);
    }

    #[test]
    fn waker_bit_positions() {
        assert_eq!(GICR_WAKER_PROCESSOR_SLEEP, 0b10);
        assert_eq!(GICR_WAKER_CHILDREN_ASLEEP, 0b100);
    }

    #[test]
    fn register_offsets() {
        assert_eq!(GICD_CTLR, 0x000);
        assert_eq!(GICD_ISENABLER, 0x100);
        assert_eq!(GICD_ICENABLER, 0x180);
        assert_eq!(GICR_CTLR, 0x0000);
        assert_eq!(GICR_TYPER, 0x0008);
        assert_eq!(GICR_WAKER, 0x0014);
        assert_eq!(GICR_IGROUPR0, 0x10080);
        assert_eq!(GICR_ISENABLER0, 0x10100);
        assert_eq!(GICR_ICENABLER0, 0x10180);
        assert_eq!(GICR_ISPENDR0, 0x10200);
        assert_eq!(GICR_ICPENDR0, 0x10280);
        assert_eq!(GICR_ICACTIVER0, 0x10380);
        assert_eq!(GICR_IPRIORITYR0, 0x10400);
        assert_eq!(GICR_ICFGR1, 0x10C04);
    }
}
