// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! AArch64 EL1 exception vectors: table, entry and exit code, fault report.
//!
//! `VBAR_EL1` points at a 2 KiB table of 16 slots, 128 bytes each. The CPU
//! picks a slot from where the exception came from (four groups) and what
//! kind it is (synchronous, IRQ, FIQ, SError). The kernel runs at EL1 on
//! `SP_EL1`, so only the second group is ever used:
//!
//! | Slot | Exception                | Handling                                   |
//! |------|--------------------------|--------------------------------------------|
//! | 4    | synchronous, EL1 on SP_EL1 | `svc` goes to the syscall handler; anything else is fatal |
//! | 5    | IRQ, EL1 on SP_EL1       | interrupt dispatch (where the tick is built) |
//! | rest | everything else          | fatal: print what happened and stop        |
//!
//! Before this table existed `VBAR_EL1` was never written, so any fault
//! jumped to whatever address the register held at reset and the kernel
//! hung without a word. Now a fault prints one `[exc] FATAL` line with the
//! syndrome, the faulting address and the return address.
//!
//! # Saved state
//!
//! Every entry saves one 800-byte frame on the interrupted stack:
//!
//! ```text
//! 0x000  x0 .. x29                     30 words
//! 0x0F0  x30, SP_EL0
//! 0x100  ELR_EL1, SPSR_EL1             <- end of the 34 words `svc_handler` reads
//! 0x110  FPCR, FPSR
//! 0x120  q0 .. q31                     32 x 16 bytes
//! 0x320  end
//! ```
//!
//! That is 68 registers. An interrupt can arrive between any two
//! instructions, so the handler
//! must leave every register as it found it. The floating-point registers
//! are saved because the handlers are ordinary Rust: this target is
//! hard-float and the compiler may use SIMD registers in any function, for
//! a `memcpy` as easily as for arithmetic. Saving them costs sixteen store
//! instructions per interrupt and removes the question.
//!
//! Handlers run with interrupts masked (the CPU sets `PSTATE.I` on entry
//! and nothing clears it), so interrupts do not nest.
//!
//! In the UEFI builds the table must not be installed while boot services
//! are running: the firmware takes its own interrupts through `VBAR_EL1`
//! when it runs at EL1.

use core::arch::global_asm;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::uart;

/// Size of the saved-register frame in bytes.
pub const FRAME_SIZE: usize = 800;
/// Words at the start of the frame that `svc_handler` treats as its
/// register array: x0-x30, `SP_EL0`, `ELR_EL1`, `SPSR_EL1`.
pub const FRAME_GPR_WORDS: usize = 34;
/// Byte offset of `FPCR` and `FPSR` in the frame.
pub const FRAME_FP_CONTROL: usize = 0x110;
/// Byte offset of `q0` in the frame.
pub const FRAME_Q0: usize = 0x120;

// The assembly below spells these numbers out. If one changes, change both.
const _: () = assert!(FRAME_GPR_WORDS * 8 == FRAME_FP_CONTROL);
const _: () = assert!(FRAME_FP_CONTROL + 16 == FRAME_Q0);
const _: () = assert!(FRAME_Q0 + 32 * 16 == FRAME_SIZE);
// SP must stay 16-byte aligned; q registers are stored 16-byte aligned.
const _: () = assert!(FRAME_SIZE.is_multiple_of(16) && FRAME_Q0.is_multiple_of(16));

/// Size and alignment of the vector table: `VBAR_EL1[10:0]` are reserved.
pub const VECTOR_TABLE_SIZE: usize = 0x800;

/// Slot number of "synchronous exception from EL1 on SP_EL1".
pub const SLOT_EL1H_SYNC: u64 = 4;

/// ESR exception class of a `brk` instruction.
pub const EC_BRK: u64 = 0x3C;

global_asm!(
    r#"
// Reserve the frame and save x0/x1, which frees x0 to carry a slot number.
.macro EXC_SAVE_HEAD
    sub     sp, sp, #800
    stp     x0, x1, [sp, #0x00]
.endm

// Save the rest. Uses x2/x3 as scratch once they are saved; leaves x0 alone.
.macro EXC_SAVE_TAIL
    stp     x2, x3, [sp, #0x10]
    stp     x4, x5, [sp, #0x20]
    stp     x6, x7, [sp, #0x30]
    stp     x8, x9, [sp, #0x40]
    stp     x10, x11, [sp, #0x50]
    stp     x12, x13, [sp, #0x60]
    stp     x14, x15, [sp, #0x70]
    stp     x16, x17, [sp, #0x80]
    stp     x18, x19, [sp, #0x90]
    stp     x20, x21, [sp, #0xA0]
    stp     x22, x23, [sp, #0xB0]
    stp     x24, x25, [sp, #0xC0]
    stp     x26, x27, [sp, #0xD0]
    stp     x28, x29, [sp, #0xE0]
    mrs     x2, sp_el0
    stp     x30, x2, [sp, #0xF0]
    mrs     x2, elr_el1
    mrs     x3, spsr_el1
    stp     x2, x3, [sp, #0x100]
    mrs     x2, fpcr
    mrs     x3, fpsr
    stp     x2, x3, [sp, #0x110]
    EXC_Q_PAIRS stp
.endm

.macro EXC_Q_PAIRS op
    \op     q0, q1, [sp, #0x120]
    \op     q2, q3, [sp, #0x140]
    \op     q4, q5, [sp, #0x160]
    \op     q6, q7, [sp, #0x180]
    \op     q8, q9, [sp, #0x1A0]
    \op     q10, q11, [sp, #0x1C0]
    \op     q12, q13, [sp, #0x1E0]
    \op     q14, q15, [sp, #0x200]
    \op     q16, q17, [sp, #0x220]
    \op     q18, q19, [sp, #0x240]
    \op     q20, q21, [sp, #0x260]
    \op     q22, q23, [sp, #0x280]
    \op     q24, q25, [sp, #0x2A0]
    \op     q26, q27, [sp, #0x2C0]
    \op     q28, q29, [sp, #0x2E0]
    \op     q30, q31, [sp, #0x300]
.endm

.macro EXC_RESTORE
    EXC_Q_PAIRS ldp
    ldp     x2, x3, [sp, #0x110]
    msr     fpcr, x2
    msr     fpsr, x3
    ldp     x2, x3, [sp, #0x100]
    msr     elr_el1, x2
    msr     spsr_el1, x3
    ldp     x30, x2, [sp, #0xF0]
    msr     sp_el0, x2
    ldp     x28, x29, [sp, #0xE0]
    ldp     x26, x27, [sp, #0xD0]
    ldp     x24, x25, [sp, #0xC0]
    ldp     x22, x23, [sp, #0xB0]
    ldp     x20, x21, [sp, #0xA0]
    ldp     x18, x19, [sp, #0x90]
    ldp     x16, x17, [sp, #0x80]
    ldp     x14, x15, [sp, #0x70]
    ldp     x12, x13, [sp, #0x60]
    ldp     x10, x11, [sp, #0x50]
    ldp     x8, x9, [sp, #0x40]
    ldp     x6, x7, [sp, #0x30]
    ldp     x4, x5, [sp, #0x20]
    ldp     x2, x3, [sp, #0x10]
    ldp     x0, x1, [sp, #0x00]
    add     sp, sp, #800
.endm

// A slot for an exception the kernel has no handler for.
.macro EXC_SLOT_FATAL slot
    .balign 0x80
    EXC_SAVE_HEAD
    mov     x0, #\slot
    b       exc_fatal_common
.endm

    .section .text.vectors, "ax"
    .balign 0x800
    .global exception_vectors
exception_vectors:
    // From EL1 while on SP_EL0. The kernel never selects SP_EL0.
    EXC_SLOT_FATAL 0
    EXC_SLOT_FATAL 1
    EXC_SLOT_FATAL 2
    EXC_SLOT_FATAL 3
    // From EL1 while on SP_EL1: where the kernel runs.
    .balign 0x80
    b       sync_exception_entry
    .if {irq_live}
    .balign 0x80
    b       irq_exception_entry
    .else
    EXC_SLOT_FATAL 5
    .endif
    EXC_SLOT_FATAL 6
    EXC_SLOT_FATAL 7
    // From EL0 in AArch64 and in AArch32. There is no EL0 code.
    EXC_SLOT_FATAL 8
    EXC_SLOT_FATAL 9
    EXC_SLOT_FATAL 10
    EXC_SLOT_FATAL 11
    EXC_SLOT_FATAL 12
    EXC_SLOT_FATAL 13
    EXC_SLOT_FATAL 14
    EXC_SLOT_FATAL 15
    // Assembly fails here if a slot outgrew its 128 bytes.
    .org exception_vectors + 0x800

    .section .text.exceptions, "ax"
    .balign 4

exc_fatal_common:
    EXC_SAVE_TAIL
    mov     x1, sp
    bl      {fatal}
    b       .

    .global sync_exception_entry
sync_exception_entry:
    EXC_SAVE_HEAD
    EXC_SAVE_TAIL
    mrs     x2, esr_el1
    lsr     x2, x2, #26
    cmp     x2, #0x15
    b.ne    1f
    mov     x0, sp
    bl      {svc}
    EXC_RESTORE
    eret
1:
    mov     x0, #4
    mov     x1, sp
    bl      {fatal}
    b       .

irq_exception_entry:
    EXC_SAVE_HEAD
    EXC_SAVE_TAIL
    mov     x0, sp
    bl      {irq}
    .if {selftest}
    bl      exc_selftest_poison
    .endif
    EXC_RESTORE
    eret
"#,
    fatal = sym exc_fatal,
    svc = sym crate::syscall::svc_handler,
    irq = sym exc_irq_dispatch,
    irq_live = const cfg!(any(feature = "qemu-virt", target_os = "uefi")) as u32,
    selftest = const cfg!(feature = "irq-selftest") as u32,
);

extern "C" {
    #[link_name = "exception_vectors"]
    static EXCEPTION_VECTORS: [u8; VECTOR_TABLE_SIZE];
}

/// Why the vector table was not installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallError {
    /// The linker placed the table at an address that is not 2 KiB aligned.
    Misaligned,
    /// FP/SIMD access traps at EL1 (`CPACR_EL1.FPEN` is not `0b11`). Every
    /// entry saves the SIMD registers, so with the table installed the
    /// first exception would fault inside its own entry code, over and
    /// over, without printing anything.
    FpDisabled,
    /// The CPU is not at EL1. `_start` drops from EL2 to EL1 and handles
    /// nothing else; entered at EL3 the kernel stays there, where
    /// exceptions go through `VBAR_EL3` and this table would never be used.
    NotEl1,
}

impl InstallError {
    /// One word for the boot log.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Misaligned => "table-misaligned",
            Self::FpDisabled => "fp-simd-disabled",
            Self::NotEl1 => "not-at-el1",
        }
    }
}

/// Whether a `CPACR_EL1` value lets EL1 use FP/SIMD without trapping.
pub const fn fp_enabled(cpacr_el1: u64) -> bool {
    (cpacr_el1 >> 20) & 0b11 == 0b11
}

const _: () = assert!(fp_enabled(crate::el2::CPACR_EL1_FPEN));
const _: () = assert!(!fp_enabled(0) && !fp_enabled(1 << 20) && !fp_enabled(1 << 21));

/// Point `VBAR_EL1` at the vector table and return the table's address.
///
/// Refuses, and installs nothing, unless the CPU is at EL1, FP/SIMD
/// access is enabled and the table is 2 KiB aligned.
///
/// # Safety
/// Call once during early boot, before interrupts are unmasked.
pub unsafe fn install() -> Result<u64, InstallError> {
    if crate::interrupts::current_el() != 1 {
        return Err(InstallError::NotEl1);
    }
    let table = table_address();
    if !is_valid_vbar(table) {
        return Err(InstallError::Misaligned);
    }
    let cpacr: u64;
    core::arch::asm!("mrs {}, cpacr_el1", out(reg) cpacr, options(nomem, nostack));
    if !fp_enabled(cpacr) {
        return Err(InstallError::FpDisabled);
    }
    crate::interrupts::set_vbar(table);
    Ok(table)
}

/// Where the linker put the vector table.
pub fn table_address() -> u64 {
    core::ptr::addr_of!(EXCEPTION_VECTORS) as u64
}

/// Make a system call that does not exist and return the answer, which
/// should be the kernel's "no such system call". This goes through the vector table, the entry
/// code, the handler and the return, without needing an interrupt.
///
/// # Safety
/// The table must be installed.
#[cfg(target_os = "uefi")]
pub unsafe fn svc_round_trip() -> i64 {
    let result: i64;
    core::arch::asm!(
        "svc #0",
        in("x8") u64::MAX,
        inlateout("x0") 0i64 => result,
        clobber_abi("C"),
    );
    result
}

/// Whether `addr` can be written to `VBAR_EL1`: the low 11 bits are reserved.
pub const fn is_valid_vbar(addr: u64) -> bool {
    addr.is_multiple_of(VECTOR_TABLE_SIZE as u64)
}

const _: () = assert!(is_valid_vbar(0x4008_1000) && is_valid_vbar(0x4008_0800));
const _: () = assert!(!is_valid_vbar(0x4008_0400) && !is_valid_vbar(0x4008_0804));

/// Interrupt entry point, called from the vector table with the saved frame.
extern "C" fn exc_irq_dispatch(_frame: *mut u64) {
    #[cfg(any(feature = "qemu-virt", target_os = "uefi"))]
    crate::tick::on_irq();
}

/// Name of a vector slot, as printed in the fault report.
pub const fn slot_name(slot: u64) -> &'static str {
    match slot {
        0 => "el1t-sync",
        1 => "el1t-irq",
        2 => "el1t-fiq",
        3 => "el1t-serror",
        4 => "el1h-sync",
        5 => "el1h-irq",
        6 => "el1h-fiq",
        7 => "el1h-serror",
        8 => "el0-a64-sync",
        9 => "el0-a64-irq",
        10 => "el0-a64-fiq",
        11 => "el0-a64-serror",
        12 => "el0-a32-sync",
        13 => "el0-a32-irq",
        14 => "el0-a32-fiq",
        15 => "el0-a32-serror",
        _ => "unknown-slot",
    }
}

/// Exception class: `ESR_EL1` bits 31:26.
pub const fn esr_class(esr: u64) -> u64 {
    (esr >> 26) & 0x3F
}

/// Name of an exception class, as printed in the fault report.
pub const fn class_name(ec: u64) -> &'static str {
    match ec {
        0x00 => "unknown-instruction",
        0x01 => "trapped-wfi-wfe",
        0x07 => "fp-simd-access-trap",
        0x0E => "illegal-execution-state",
        0x15 => "svc",
        0x16 => "hvc",
        0x18 => "system-register-trap",
        0x20 => "instruction-abort-lower-el",
        0x21 => "instruction-abort",
        0x22 => "pc-alignment",
        0x24 => "data-abort-lower-el",
        0x25 => "data-abort",
        0x26 => "sp-alignment",
        0x2C => "fp-exception",
        0x2F => "serror",
        0x30 => "breakpoint-lower-el",
        0x31 => "breakpoint",
        0x3C => "brk",
        _ => "other",
    }
}

const _: () = assert!(esr_class(0xF200_005A) == EC_BRK);
const _: () = assert!(esr_class(0x5600_0000) == 0x15);
const _: () = assert!(esr_class(0x9600_0010) == 0x25);
const _: () = assert!(esr_class(0x1FE0_0000) == 0x07);

/// Set once the fault report starts, so a fault inside the report itself
/// stops quietly instead of printing reports for ever.
static FATAL_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Report an exception nothing handles, then stop.
///
/// Reached with interrupts masked. `frame` is the saved-register frame.
extern "C" fn exc_fatal(slot: u64, frame: *const u64) -> ! {
    // Plain load and store: one core, interrupts masked.
    if FATAL_ACTIVE.load(Ordering::Relaxed) {
        stop();
    }
    FATAL_ACTIVE.store(true, Ordering::Relaxed);

    let (esr, elr, far, spsr) = fault_registers();
    let ec = esr_class(esr);
    // SAFETY: the entry code passes its own stack pointer, which holds the
    // frame it has just written. Word 30 is the interrupted x30.
    let lr = unsafe { frame.add(30).read() };

    uart::puts("\n[exc] FATAL slot=");
    #[cfg(all(feature = "cooling-test", target_os = "uefi"))]
    crate::cooling_test::point("in-report");
    uart::put_dec(slot);
    uart::puts(" (");
    uart::puts(slot_name(slot));
    uart::puts(") esr=0x");
    uart::put_hex(esr);
    uart::puts(" ec=0x");
    uart::put_hex(ec);
    uart::puts(" (");
    uart::puts(class_name(ec));
    uart::puts(") elr=0x");
    uart::put_hex(elr);
    uart::puts(" far=0x");
    uart::put_hex(far);
    uart::puts(" spsr=0x");
    uart::put_hex(spsr);
    uart::puts(" lr=0x");
    uart::put_hex(lr);
    uart::puts(" sp=0x");
    uart::put_hex(frame as u64 + FRAME_SIZE as u64);
    uart::puts("\n[exc] halted\n");
    // A running tick timer keeps its interrupt pending, and a pending
    // interrupt wakes `wfi` even while it is masked: without this the
    // halt loop below would spin at full speed instead of idling.
    #[cfg(any(feature = "qemu-virt", target_os = "uefi"))]
    crate::tick::stop();
    stop();
}

fn fault_registers() -> (u64, u64, u64, u64) {
    let (esr, elr, far, spsr): (u64, u64, u64, u64);
    // SAFETY: reads of EL1 exception registers, legal at EL1.
    unsafe {
        core::arch::asm!(
            "mrs {esr}, esr_el1",
            "mrs {elr}, elr_el1",
            "mrs {far}, far_el1",
            "mrs {spsr}, spsr_el1",
            esr = out(reg) esr,
            elr = out(reg) elr,
            far = out(reg) far,
            spsr = out(reg) spsr,
            options(nomem, nostack, preserves_flags),
        );
    }
    (esr, elr, far, spsr)
}

/// The end of a fatal error. Where the kernel has a fan to look after, that
/// comes first.
#[cfg(all(feature = "uefi", target_os = "uefi"))]
fn stop() -> ! {
    crate::cooling::end_fatal()
}

#[cfg(not(all(feature = "uefi", target_os = "uefi")))]
fn stop() -> ! {
    loop {
        // SAFETY: interrupts are masked here. `wfi` idles the core until
        // something is pending and then returns, so it sits in a loop.
        unsafe {
            core::arch::asm!("wfi", options(nomem, nostack, preserves_flags));
        }
    }
}
