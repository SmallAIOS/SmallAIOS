// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Boot-time checks of the exception entry and exit code (feature
//! `irq-selftest`, never part of a normal build).
//!
//! The entry code saves and restores 68 registers with hand-written
//! offsets. A wrong offset would corrupt one register of whatever code an
//! interrupt lands in, which shows up rarely and far from the cause. A
//! heartbeat on the console does not prove the offsets are right, so this
//! build checks them directly:
//!
//! 1. **Registers survive interrupts.** In this build the interrupt entry
//!    calls `exc_selftest_poison` after the handler returns and before the
//!    frame is restored. It overwrites x0-x29, q0-q31, FPCR, FPSR,
//!    `SP_EL0`, `ELR_EL1` and `SPSR_EL1` (x30 is already overwritten by
//!    the call itself). A routine then holds known values in registers
//!    across several timer interrupts and reads them back.
//!
//!    The routine needs a few registers for itself, so it runs twice with
//!    a different scratch register each time. Between the two passes every
//!    general-purpose register is compared: x0-x18 and x25-x29 hold
//!    patterns in both passes, x23 and x24 in one pass each, x19-x22 hold
//!    the routine's own pointers and target (compared with what was passed
//!    in) and x30 is compared with its value on entry. q0-q31, FPCR, FPSR
//!    and `SP_EL0` hold patterns in both passes.
//!
//!    `ELR_EL1` and `SPSR_EL1` cannot hold a pattern. If either is not
//!    restored, the return from the interrupt goes to the poison address
//!    or into an invalid state, and the fault report shows it.
//! 2. **`svc` round trip.** A system call with an unknown number must come
//!    back with "no such syscall" in x0. This goes through the synchronous
//!    entry, `svc_handler`, and the return.
//! 3. **Fault report.** A `brk` instruction must produce the `[exc] FATAL`
//!    line naming slot 4 and exception class 0x3C. It does not return, so
//!    it runs last.
//!
//! What this does not cover: the condition flags (they live in
//! `SPSR_EL1`, which is only checked as described above), and the
//! fatal-only vector slots other than slot 4.

use core::arch::global_asm;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::{exceptions, tick, uart};

/// Timer interrupts each pass of the register check waits through.
const HOLD_IRQS: u64 = 8;

/// `FPCR` value held during the check: round towards plus infinity and
/// default-NaN mode. Any value other than the reset value would do.
const HELD_FPCR: u64 = (1 << 25) | (1 << 22);
/// `FPSR` value held during the check: all the cumulative exception flags.
const HELD_FPSR: u64 = 0x0800_009F;
/// `SP_EL0` value held during the check. The kernel never uses `SP_EL0`.
const HELD_SP_EL0: u64 = 0x5A5A_0000_0000_0E10;

/// Immediate of the `brk` used for the fault-report check.
const BRK_IMMEDIATE: u64 = 0x5A;

/// How often `exc_selftest_poison` has run.
static POISON_CALLS: AtomicU64 = AtomicU64::new(0);

/// Register values handed to and returned by the hold routines.
#[repr(C, align(16))]
struct Registers {
    /// x0-x29. On input, x19-x22 and the pass's scratch register are not
    /// loaded.
    x: [u64; 30],
    q: [[u64; 2]; 32],
    fpcr: u64,
    fpsr: u64,
    /// On output: x30 after the wait, x30 on entry, x19, x20, x21, x22,
    /// `SP_EL0`. On input only `SP_EL0` is read.
    extra: [u64; 8],
}

const EXTRA_LR_AFTER: usize = 0;
const EXTRA_LR_ENTRY: usize = 1;
const EXTRA_X19: usize = 2;
const EXTRA_X20: usize = 3;
const EXTRA_X21: usize = 4;
const EXTRA_X22: usize = 5;
const EXTRA_SP_EL0: usize = 6;

// The assembly below spells these offsets out.
const _: () = assert!(core::mem::offset_of!(Registers, q) == 240);
const _: () = assert!(core::mem::offset_of!(Registers, fpcr) == 752);
const _: () = assert!(core::mem::offset_of!(Registers, fpsr) == 760);
const _: () = assert!(core::mem::offset_of!(Registers, extra) == 768);
const _: () = assert!(core::mem::size_of::<Registers>() == 832);

global_asm!(
    r#"
    .section .text.exceptions, "ax"
    .balign 4

// Called from the interrupt entry after the handler and before the frame
// is restored. Counts the call, then overwrites everything the frame
// restores except x30, which the call itself has already overwritten.
    .global exc_selftest_poison
exc_selftest_poison:
    adrp    x1, {calls}
    add     x1, x1, :lo12:{calls}
    ldr     x2, [x1]
    add     x2, x2, #1
    str     x2, [x1]
    mov     x0, #0xdead
    movk    x0, #0xdead, lsl #16
    movk    x0, #0xdead, lsl #32
    movk    x0, #0xdead, lsl #48
    .irp n, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    dup     v\n\().2d, x0
    .endr
    mov     x1, #0x00c00000
    msr     fpcr, x1
    mov     x1, #0x1f
    msr     fpsr, x1
    msr     sp_el0, x0
    msr     elr_el1, x0
    msr     spsr_el1, x0
    .irp n, 1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29
    mov     x\n, x0
    .endr
    ret

// name(in: x0, out: x1, counter: x2, target: x3)
// Load the registers from `in`, wait until `*counter` reaches `target`,
// store them to `out`. x19-x22 keep the four arguments. `scratch` is the
// one register used for the wait; `held` is the register that is the
// scratch of the other pass and holds a pattern in this one.
.macro EXC_SELFTEST_HOLD name, scratch, held
    .global \name
\name:
    sub     sp, sp, #192
    stp     x19, x20, [sp, #0]
    stp     x21, x22, [sp, #16]
    stp     x23, x24, [sp, #32]
    stp     x25, x26, [sp, #48]
    stp     x27, x28, [sp, #64]
    stp     x29, x30, [sp, #80]
    stp     d8, d9, [sp, #96]
    stp     d10, d11, [sp, #112]
    stp     d12, d13, [sp, #128]
    stp     d14, d15, [sp, #144]
    mrs     x19, fpcr
    mrs     x20, fpsr
    stp     x19, x20, [sp, #160]
    mrs     x19, sp_el0
    str     x19, [sp, #176]
    mov     x19, x0
    mov     x20, x1
    mov     x21, x2
    mov     x22, x3
    ldr     x\scratch, [x19, #816]
    msr     sp_el0, x\scratch
    ldr     x\scratch, [x19, #752]
    msr     fpcr, x\scratch
    ldr     x\scratch, [x19, #760]
    msr     fpsr, x\scratch
    .irp n, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    ldr     q\n, [x19, #(240 + \n * 16)]
    .endr
    .irp n, \held,25,26,27,28,29,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18
    ldr     x\n, [x19, #(\n * 8)]
    .endr
1:
    ldr     x\scratch, [x21]
    cmp     x\scratch, x22
    b.lo    1b
    .irp n, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,\held,25,26,27,28,29
    str     x\n, [x20, #(\n * 8)]
    .endr
    .irp n, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    str     q\n, [x20, #(240 + \n * 16)]
    .endr
    mrs     x\scratch, fpcr
    str     x\scratch, [x20, #752]
    mrs     x\scratch, fpsr
    str     x\scratch, [x20, #760]
    // x30 was never reloaded: report it next to the value saved on entry.
    str     x30, [x20, #768]
    ldr     x\scratch, [sp, #88]
    str     x\scratch, [x20, #776]
    // The routine's own registers, for comparison with the arguments. If
    // x20 itself was changed, these stores miss `out` and it stays zero.
    str     x19, [x20, #784]
    str     x20, [x20, #792]
    str     x21, [x20, #800]
    str     x22, [x20, #808]
    mrs     x\scratch, sp_el0
    str     x\scratch, [x20, #816]
    ldr     x19, [sp, #176]
    msr     sp_el0, x19
    ldp     x19, x20, [sp, #160]
    msr     fpcr, x19
    msr     fpsr, x20
    ldp     d14, d15, [sp, #144]
    ldp     d12, d13, [sp, #128]
    ldp     d10, d11, [sp, #112]
    ldp     d8, d9, [sp, #96]
    ldp     x29, x30, [sp, #80]
    ldp     x27, x28, [sp, #64]
    ldp     x25, x26, [sp, #48]
    ldp     x23, x24, [sp, #32]
    ldp     x21, x22, [sp, #16]
    ldp     x19, x20, [sp, #0]
    add     sp, sp, #192
    ret
.endm

    EXC_SELFTEST_HOLD exc_selftest_hold_a, 23, 24
    EXC_SELFTEST_HOLD exc_selftest_hold_b, 24, 23

// exc_selftest_svc(number: x0) -> x0
    .global exc_selftest_svc
exc_selftest_svc:
    mov     x8, x0
    svc     #0
    ret
"#,
    calls = sym POISON_CALLS,
);

type HoldFn = unsafe extern "C" fn(*const Registers, *mut Registers, *const u64, u64);

extern "C" {
    fn exc_selftest_hold_a(
        i: *const Registers,
        o: *mut Registers,
        counter: *const u64,
        target: u64,
    );
    fn exc_selftest_hold_b(
        i: *const Registers,
        o: *mut Registers,
        counter: *const u64,
        target: u64,
    );
    fn exc_selftest_svc(number: u64) -> i64;
}

const fn zeroed() -> Registers {
    Registers {
        x: [0; 30],
        q: [[0; 2]; 32],
        fpcr: 0,
        fpsr: 0,
        extra: [0; 8],
    }
}

fn pattern() -> Registers {
    let mut r = zeroed();
    r.fpcr = HELD_FPCR;
    r.fpsr = HELD_FPSR;
    r.extra[EXTRA_SP_EL0] = HELD_SP_EL0;
    for (i, x) in r.x.iter_mut().enumerate() {
        *x = 0x5A5A_0000_0000_0100 + i as u64;
    }
    for (i, q) in r.q.iter_mut().enumerate() {
        *q = [
            0x1111_0000_0000_0200 + i as u64,
            0x2222_0000_0000_0300 + i as u64,
        ];
    }
    r
}

/// What the routine's own registers should hold after the wait.
struct Expected {
    input: u64,
    output: u64,
    counter: u64,
    target: u64,
}

/// Name and number of the first register that changed, if any.
/// `scratch` is the one register this pass could not hold a pattern in.
fn first_difference(
    want: &Registers,
    got: &Registers,
    own: &Expected,
    scratch: usize,
) -> Option<(&'static str, u64)> {
    for i in 0..30 {
        if (19..=22).contains(&i) || i == scratch {
            continue;
        }
        if want.x[i] != got.x[i] {
            return Some(("x", i as u64));
        }
    }
    let own_registers = [
        (EXTRA_X19, own.input, 19),
        (EXTRA_X20, own.output, 20),
        (EXTRA_X21, own.counter, 21),
        (EXTRA_X22, own.target, 22),
    ];
    for (slot, value, n) in own_registers {
        if got.extra[slot] != value {
            return Some(("x", n));
        }
    }
    if got.extra[EXTRA_LR_AFTER] != got.extra[EXTRA_LR_ENTRY] || got.extra[EXTRA_LR_ENTRY] == 0 {
        return Some(("x", 30));
    }
    for i in 0..32 {
        if want.q[i] != got.q[i] {
            return Some(("q", i as u64));
        }
    }
    if want.fpcr != got.fpcr {
        return Some(("fpcr", 0));
    }
    if want.fpsr != got.fpsr {
        return Some(("fpsr", 0));
    }
    if want.extra[EXTRA_SP_EL0] != got.extra[EXTRA_SP_EL0] {
        return Some(("sp_el", 0));
    }
    None
}

/// One pass of the register check. Prints its own result line.
fn hold_pass(pass: u64, hold: HoldFn, scratch: usize) {
    let want = pattern();
    let mut got = zeroed();
    let counter = tick::timer_irqs_ptr();
    // Interrupts are on, so one can land between two reads. The order of
    // the four reads is chosen so that this can only make `poisoned`
    // larger than `taken`, never smaller: overwrites are read first here
    // and last below.
    let poisons_before = POISON_CALLS.load(Ordering::Relaxed);
    let irqs_before = tick::timer_irqs();
    let target = irqs_before + HOLD_IRQS;
    let own = Expected {
        input: &want as *const Registers as u64,
        output: &mut got as *mut Registers as u64,
        counter: counter as u64,
        target,
    };
    // SAFETY: both pointers are valid for the whole struct; the counter is
    // a static the interrupt handler advances.
    unsafe {
        hold(&want, &mut got, counter, target);
    }
    let taken = tick::timer_irqs() - irqs_before;
    let poisoned = POISON_CALLS.load(Ordering::Relaxed) - poisons_before;

    uart::puts("[selftest] registers, pass ");
    uart::put_dec(pass);
    uart::puts(" of 2 (");
    uart::put_dec(taken);
    uart::puts(" interrupts, ");
    uart::put_dec(poisoned);
    uart::puts(" overwrites): ");
    match first_difference(&want, &got, &own, scratch) {
        Some((name, n)) => {
            uart::puts("FAIL (");
            uart::puts(name);
            uart::put_dec(n);
            uart::puts(" changed)\n");
        }
        None if taken < HOLD_IRQS => uart::puts("FAIL (too few interrupts)\n"),
        None if poisoned < taken => uart::puts("FAIL (registers were not overwritten)\n"),
        None => uart::puts("PASS\n"),
    }
}

/// Run the checks. Does not return: the last one is a deliberate fault.
pub fn run() -> ! {
    uart::puts("[selftest] exception entry/exit checks (irq-selftest build)\n");

    hold_pass(1, exc_selftest_hold_a, 23);
    hold_pass(2, exc_selftest_hold_b, 24);

    // SAFETY: `svc` enters the installed synchronous vector and returns.
    let result = unsafe { exc_selftest_svc(u64::MAX) };
    let no_such_syscall = smallaios_kernel::syscall::SyscallError::NoSys.as_i64();
    uart::puts("[selftest] svc round trip: ");
    if result == no_such_syscall {
        uart::puts("PASS\n");
    } else {
        uart::puts("FAIL (x0=0x");
        uart::put_hex(result as u64);
        uart::puts(")\n");
    }

    uart::puts("[selftest] brk next: expect FATAL slot=");
    uart::put_dec(exceptions::SLOT_EL1H_SYNC);
    uart::puts(" ec=0x");
    uart::put_hex(exceptions::EC_BRK);
    uart::puts(" esr=0x");
    uart::put_hex((exceptions::EC_BRK << 26) | (1 << 25) | BRK_IMMEDIATE);
    uart::puts("\n");
    // SAFETY: deliberate fault; the vector table reports it and halts.
    unsafe {
        core::arch::asm!("brk #0x5A", options(nomem, nostack));
    }
    uart::puts("[selftest] FAIL: brk returned\n");
    crate::halt_loop();
}
