// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! ARM64 interrupt handling: GIC, Generic Timer, exception vectors.
//!
//! GIC drivers live in separate modules: [`crate::gicv3`] for the
//! GICv3 platforms (`qemu-virt`, `tegra234`) and [`crate::gicv2`] for
//! `tegra-x1`. The GICv3 entry points are re-exported here so callers
//! using the `interrupts::` path keep working.
//!
//! Timer, VBAR, and PSCI are platform-independent (same on both).
//!
//! Interrupt layout:
//! - SGI 0-15: Software Generated Interrupts (IPI)
//! - PPI 16-31: Private Peripheral Interrupts (timer, PMU)
//! - SPI 32+: Shared Peripheral Interrupts (I/O devices)

use core::arch::asm;

/// Interrupt IDs.
pub const TIMER_IRQ: u32 = 30; // EL1 physical timer PPI
/// EL1 virtual timer PPI. The scheduler tick uses this timer: see
/// [`vtimer_start`].
pub const VTIMER_IRQ: u32 = 27;
pub const IPI_IRQ: u32 = 0; // SGI 0

// ─── GICv3 re-export ─────────────────────────────────────────────────────────
//
// The GICv3 driver was extracted to `crate::gicv3` (OpenSpec
// `unikernel-orin-bringup-v1` task 2.13) so the `tegra234` platform can
// share the exact same code path as `qemu-virt`. Re-exported here, on
// the GICv3 platforms only, so existing `interrupts::`-path callers
// keep resolving (task 2.14: `gicv3` for `qemu-virt` + `tegra234`,
// `gicv2` stays for `tegra-x1`).
#[cfg(any(feature = "qemu-virt", feature = "tegra234"))]
pub use crate::gicv3::{icc_eoir, icc_iar, init_gicd, init_gicr, init_icc, send_sgi};

// ─── ARM64 Generic Timer (platform-independent) ─────────────────────────────
//
// EL1 physical timer helpers, for the Tegra X1 GICv2 path (not wired up)
// and for the tick's fallback, see [`Timer`]. The tick prefers the virtual
// timer further down.

/// Initialize the EL1 physical timer with a periodic-like countdown.
///
/// # Safety
/// Must be called after GIC is initialized.
pub unsafe fn init_timer(ticks: u64) {
    asm!("msr cntp_tval_el0, {}", in(reg) ticks, options(nomem, nostack));
    asm!("msr cntp_ctl_el0, {}", in(reg) 1u64, options(nomem, nostack));
}

/// Reload the timer for the next tick.
pub fn timer_reload(ticks: u64) {
    unsafe {
        asm!("msr cntp_tval_el0, {}", in(reg) ticks, options(nomem, nostack));
    }
}

/// Disable the timer interrupt.
pub fn timer_disable() {
    unsafe {
        asm!("msr cntp_ctl_el0, {}", in(reg) 0b10u64, options(nomem, nostack));
    }
}

/// Read the timer control register status.
pub fn timer_status() -> u64 {
    let val: u64;
    unsafe {
        asm!("mrs {}, cntp_ctl_el0", out(reg) val, options(nomem, nostack));
    }
    val
}

// ─── Virtual timer (the scheduler tick) ─────────────────────────────────────
//
// The tick uses the EL1 *virtual* timer (`CNTV_*`, PPI 27) and not the
// physical one above. A hypervisor can trap the physical timer and
// counter (`CNTHCTL_EL2`), and KVM without VHE emulates every access to
// them; the virtual timer cannot be trapped on ARMv8.0 and is the one a
// guest is meant to use. With no hypervisor the two count the same once
// `_start` has zeroed `CNTVOFF_EL2`. One code path is therefore meant to
// serve QEMU, KVM on the Jetson, and bare metal. So far it has run under
// QEMU's emulation only.

/// `CNTV_CTL_EL0.ENABLE`.
pub const CNTV_CTL_ENABLE: u64 = 1 << 0;
/// `CNTV_CTL_EL0.IMASK`: timer runs but its interrupt is masked.
pub const CNTV_CTL_IMASK: u64 = 1 << 1;
/// `CNTV_CTL_EL0.ISTATUS`: the timer condition is met (read-only).
pub const CNTV_CTL_ISTATUS: u64 = 1 << 2;

// Checked at build time: this crate's unit tests are not run in CI.
const _: () = assert!(CNTV_CTL_ENABLE == 0b001 && CNTV_CTL_IMASK == 0b010);
const _: () = assert!(CNTV_CTL_ISTATUS == 0b100);
const _: () = assert!(VTIMER_IRQ >= 16 && VTIMER_IRQ < 32);

/// Read the virtual counter (`CNTVCT_EL0`).
pub fn vcounter() -> u64 {
    let val: u64;
    unsafe {
        asm!("mrs {}, cntvct_el0", out(reg) val, options(nomem, nostack));
    }
    val
}

/// Read the virtual timer's compare value (`CNTV_CVAL_EL0`).
pub fn vtimer_deadline() -> u64 {
    let val: u64;
    unsafe {
        asm!("mrs {}, cntv_cval_el0", out(reg) val, options(nomem, nostack));
    }
    val
}

/// Set the virtual timer's compare value. The timer's interrupt line is
/// high for as long as the counter is at or past this value, so moving it
/// into the future is also what lowers the line.
pub fn vtimer_set_deadline(deadline: u64) {
    unsafe {
        asm!("msr cntv_cval_el0, {}", in(reg) deadline, options(nomem, nostack));
        // Make sure the write has taken effect before the caller's next
        // step, which in the interrupt handler is the end-of-interrupt.
        asm!("isb", options(nomem, nostack));
    }
}

/// Start the virtual timer with its first interrupt at `deadline`.
///
/// # Safety
/// The interrupt controller must be ready to deliver [`VTIMER_IRQ`] and an
/// IRQ handler must be installed before interrupts are unmasked.
pub unsafe fn vtimer_start(deadline: u64) {
    vtimer_set_deadline(deadline);
    asm!("msr cntv_ctl_el0, {}", in(reg) CNTV_CTL_ENABLE, options(nomem, nostack));
    asm!("isb", options(nomem, nostack));
}

/// Stop the virtual timer and mask its interrupt.
pub fn vtimer_stop() {
    unsafe {
        asm!("msr cntv_ctl_el0, {}", in(reg) CNTV_CTL_IMASK, options(nomem, nostack));
        asm!("isb", options(nomem, nostack));
    }
}

/// Read the virtual timer's control register (`CNTV_CTL_EL0`).
pub fn vtimer_control() -> u64 {
    let val: u64;
    unsafe {
        asm!("mrs {}, cntv_ctl_el0", out(reg) val, options(nomem, nostack));
    }
    val
}

// ─── Either timer, for the tick ─────────────────────────────────────────────

/// Which EL1 timer drives the tick.
///
/// The virtual one is the normal choice (see above). The physical one is
/// there for hardware whose secure firmware keeps the virtual timer's
/// interrupt: UEFI on Tegra234 is known to use the physical timer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timer {
    Virtual,
    Physical,
}

impl Timer {
    /// The private interrupt the timer raises.
    pub const fn irq(self) -> u32 {
        match self {
            Self::Virtual => VTIMER_IRQ,
            Self::Physical => TIMER_IRQ,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Virtual => "virtual timer",
            Self::Physical => "physical timer",
        }
    }

    /// The counter this timer compares against.
    pub fn counter(self) -> u64 {
        match self {
            Self::Virtual => vcounter(),
            Self::Physical => {
                let val: u64;
                unsafe {
                    asm!("mrs {}, cntpct_el0", out(reg) val, options(nomem, nostack));
                }
                val
            }
        }
    }

    pub fn deadline(self) -> u64 {
        match self {
            Self::Virtual => vtimer_deadline(),
            Self::Physical => {
                let val: u64;
                unsafe {
                    asm!("mrs {}, cntp_cval_el0", out(reg) val, options(nomem, nostack));
                }
                val
            }
        }
    }

    /// As [`vtimer_set_deadline`].
    pub fn set_deadline(self, deadline: u64) {
        match self {
            Self::Virtual => vtimer_set_deadline(deadline),
            Self::Physical => unsafe {
                asm!("msr cntp_cval_el0, {}", in(reg) deadline, options(nomem, nostack));
                asm!("isb", options(nomem, nostack));
            },
        }
    }

    /// Start the timer with its first interrupt at `deadline`.
    ///
    /// # Safety
    /// As [`vtimer_start`].
    pub unsafe fn start(self, deadline: u64) {
        match self {
            Self::Virtual => vtimer_start(deadline),
            Self::Physical => {
                self.set_deadline(deadline);
                asm!("msr cntp_ctl_el0, {}", in(reg) CNTV_CTL_ENABLE, options(nomem, nostack));
                asm!("isb", options(nomem, nostack));
            }
        }
    }

    /// Stop the timer and mask its interrupt.
    pub fn stop(self) {
        match self {
            Self::Virtual => vtimer_stop(),
            Self::Physical => {
                timer_disable();
                unsafe { asm!("isb", options(nomem, nostack)) };
            }
        }
    }

    /// The control register. Same bits for both timers.
    pub fn control(self) -> u64 {
        match self {
            Self::Virtual => vtimer_control(),
            Self::Physical => timer_status(),
        }
    }
}

// ─── CPU interrupt mask ─────────────────────────────────────────────────────

/// `ISR_EL1.I`: an IRQ is pending at the CPU, whether or not it is masked.
pub const ISR_EL1_IRQ: u64 = 1 << 7;

/// Read `ISR_EL1`: which interrupt kinds are pending at this CPU.
pub fn pending_at_cpu() -> u64 {
    let val: u64;
    unsafe {
        asm!("mrs {}, isr_el1", out(reg) val, options(nomem, nostack));
    }
    val
}

/// Let the CPU take IRQs (clear `PSTATE.I`). FIQ, SError and debug
/// exceptions stay masked.
///
/// # Safety
/// `VBAR_EL1` must point at a vector table with a working IRQ entry.
pub unsafe fn irq_unmask() {
    asm!("msr daifclr, #2", options(nomem, nostack));
    // After this synchronisation an interrupt that is already pending
    // has been taken by the time the function returns.
    asm!("isb", options(nomem, nostack));
}

/// Stop the CPU taking IRQs (set `PSTATE.I`).
pub fn irq_mask() {
    unsafe {
        asm!("msr daifset, #2", options(nomem, nostack));
    }
}

/// The exception level the CPU is running at (`CurrentEL`).
pub fn current_el() -> u64 {
    let val: u64;
    unsafe {
        asm!("mrs {}, CurrentEL", out(reg) val, options(nomem, nostack));
    }
    (val >> 2) & 0x3
}

// ─── Exception Vector Table ─────────────────────────────────────────────────

/// Install the exception vector table.
///
/// # Safety
/// The vector table must be properly aligned (2 KiB) and contain
/// valid exception handlers.
pub unsafe fn set_vbar(vbar: u64) {
    asm!("msr vbar_el1, {}", in(reg) vbar, options(nomem, nostack));
    asm!("isb", options(nomem, nostack));
}

// ─── PSCI (Power State Coordination Interface) ──────────────────────────────

const PSCI_CPU_ON: u64 = 0xC400_0003;
#[cfg(not(feature = "contained"))]
const PSCI_SYSTEM_OFF: u64 = 0x8400_0008;

/// Ask the firmware to switch the machine off (PSCI 1.1, 5.10). Does not
/// return if it works. `hvc` is for machines whose device tree says that a
/// hypervisor answers, not the firmware.
#[cfg(not(feature = "contained"))]
pub fn psci_system_off(hvc: bool) -> i64 {
    let mut x0 = PSCI_SYSTEM_OFF;
    // SAFETY: a firmware call. By its calling convention it may change
    // x0-x17 and keeps everything else.
    unsafe {
        if hvc {
            asm!("hvc #0", inout("x0") x0, out("x1") _, out("x2") _, out("x3") _, clobber_abi("C"), options(nostack));
        } else {
            asm!("smc #0", inout("x0") x0, out("x1") _, out("x2") _, out("x3") _, clobber_abi("C"), options(nostack));
        }
    }
    x0 as i64
}

/// Call the firmware by the device tree's method, with a function number and
/// three arguments (Arm DEN0028, the SMC calling convention). Returns what the
/// firmware leaves in `x0`.
///
/// # Safety
/// The function and its arguments must be ones that the firmware of this
/// machine takes, by this method, and that do nothing the caller does not
/// mean: this can start a core or switch the machine off.
#[cfg(not(feature = "contained"))]
pub unsafe fn psci_call(hvc: bool, function: u64, arguments: [u64; 3]) -> i64 {
    let mut x0 = function;
    let [a1, a2, a3] = arguments;
    // SAFETY: a firmware call, as the caller promises. By its calling
    // convention it may change x0-x17 and keeps everything else.
    unsafe {
        if hvc {
            asm!("hvc #0", inout("x0") x0, inout("x1") a1 => _, inout("x2") a2 => _, inout("x3") a3 => _, clobber_abi("C"), options(nostack));
        } else {
            asm!("smc #0", inout("x0") x0, inout("x1") a1 => _, inout("x2") a2 => _, inout("x3") a3 => _, clobber_abi("C"), options(nostack));
        }
    }
    x0 as i64
}

/// Start an application processor using PSCI CPU_ON.
///
/// # Safety
/// `target_cpu` must be a valid MPIDR value, `entry_point` must be
/// a valid code address with an appropriate stack set up.
pub unsafe fn psci_cpu_on(target_cpu: u64, entry_point: u64, context_id: u64) -> i64 {
    let result: i64;
    asm!(
        "mov x0, {func}",
        "mov x1, {target}",
        "mov x2, {entry}",
        "mov x3, {ctx}",
        "smc #0",
        "mov {result}, x0",
        func = in(reg) PSCI_CPU_ON,
        target = in(reg) target_cpu,
        entry = in(reg) entry_point,
        ctx = in(reg) context_id,
        result = out(reg) result,
        out("x0") _,
        out("x1") _,
        out("x2") _,
        out("x3") _,
        options(nomem, nostack),
    );
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_interrupt_constants() {
        assert_eq!(TIMER_IRQ, 30);
        assert_eq!(VTIMER_IRQ, 27);
        assert_eq!(IPI_IRQ, 0);
    }
}
