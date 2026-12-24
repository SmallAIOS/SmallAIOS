// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Boot-time checks of the exception entry and exit code (feature
//! `irq-selftest`, never part of a normal build).
//!
//! The entry code saves and restores 66 registers with hand-written
//! offsets. A wrong offset would corrupt one register of whatever code an
//! interrupt lands in, which shows up rarely and far from the cause. A
//! heartbeat on the console does not prove the offsets are right, so this
//! build checks them directly:
//!
//! 1. **Registers survive interrupts.** In this build the interrupt entry
//!    overwrites every register after the handler returns and before the
//!    frame is restored. A routine then holds known values in x0-x18,
//!    x24-x29, q0-q31, FPCR and FPSR across several timer interrupts and
//!    reads them back. Any register the frame misses, or restores from
//!    the wrong place, comes back changed.
//! 2. **`svc` round trip.** A system call with an unknown number must come
//!    back with "no such syscall" in x0. This goes through the synchronous
//!    entry, `svc_handler`, and the return.
//! 3. **Fault report.** A `brk` instruction must produce the `[exc] FATAL`
//!    line naming slot 4 and exception class 0x3C. It does not return, so
//!    it runs last.

use core::arch::global_asm;

use crate::{exceptions, tick, uart};

/// Timer interrupts the register check waits through.
const HOLD_IRQS: u64 = 8;

/// `FPCR` value held during the check: round towards plus infinity and
/// default-NaN mode. Any value other than the reset value would do.
const HELD_FPCR: u64 = (1 << 25) | (1 << 22);
/// `FPSR` value held during the check: all the cumulative exception flags.
const HELD_FPSR: u64 = 0x0800_009F;

/// Immediate of the `brk` used for the fault-report check.
const BRK_IMMEDIATE: u64 = 0x5A;

/// Register values handed to and returned by `exc_selftest_hold`.
///
/// `x[19]..x[23]` are not loaded (the routine uses those registers
/// itself). On return `x[19]` holds x30 as it was after the wait and
/// `x[20]` the value it had on entry.
#[repr(C, align(16))]
struct Registers {
    x: [u64; 30],
    q: [[u64; 2]; 32],
    fpcr: u64,
    fpsr: u64,
}

// The assembly below spells these offsets out.
const _: () = assert!(core::mem::offset_of!(Registers, q) == 240);
const _: () = assert!(core::mem::offset_of!(Registers, fpcr) == 752);
const _: () = assert!(core::mem::offset_of!(Registers, fpsr) == 760);
const _: () = assert!(core::mem::size_of::<Registers>() == 768);

global_asm!(
    r#"
    .section .text.exceptions, "ax"
    .balign 4

// Called from the interrupt entry after the handler and before the frame
// is restored. Overwrites every register the frame is responsible for.
    .global exc_selftest_poison
exc_selftest_poison:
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
    .irp n, 1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29
    mov     x\n, x0
    .endr
    ret

// exc_selftest_hold(in: x0, out: x1, counter: x2, wait: x3)
// Load the registers from `in`, wait until `*counter` has advanced by
// `wait`, store them to `out`.
    .global exc_selftest_hold
exc_selftest_hold:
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
    mov     x19, x0
    mov     x20, x1
    mov     x21, x2
    ldr     x22, [x21]
    add     x22, x22, x3
    ldr     x23, [x19, #752]
    msr     fpcr, x23
    ldr     x23, [x19, #760]
    msr     fpsr, x23
    .irp n, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    ldr     q\n, [x19, #(240 + \n * 16)]
    .endr
    .irp n, 24,25,26,27,28,29,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18
    ldr     x\n, [x19, #(\n * 8)]
    .endr
1:
    ldr     x23, [x21]
    cmp     x23, x22
    b.lo    1b
    .irp n, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,24,25,26,27,28,29
    str     x\n, [x20, #(\n * 8)]
    .endr
    .irp n, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31
    str     q\n, [x20, #(240 + \n * 16)]
    .endr
    mrs     x23, fpcr
    str     x23, [x20, #752]
    mrs     x23, fpsr
    str     x23, [x20, #760]
    // x30 was never reloaded: report it next to the value saved on entry.
    str     x30, [x20, #(19 * 8)]
    ldr     x23, [sp, #88]
    str     x23, [x20, #(20 * 8)]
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

// exc_selftest_svc(number: x0) -> x0
    .global exc_selftest_svc
exc_selftest_svc:
    mov     x8, x0
    svc     #0
    ret
"#
);

extern "C" {
    fn exc_selftest_hold(
        input: *const Registers,
        output: *mut Registers,
        counter: *const u64,
        wait: u64,
    );
    fn exc_selftest_svc(number: u64) -> i64;
}

fn pattern() -> Registers {
    let mut r = Registers {
        x: [0; 30],
        q: [[0; 2]; 32],
        fpcr: HELD_FPCR,
        fpsr: HELD_FPSR,
    };
    let mut i = 0;
    while i < 30 {
        r.x[i] = 0x5A5A_0000_0000_0100 + i as u64;
        i += 1;
    }
    let mut i = 0;
    while i < 32 {
        r.q[i] = [
            0x1111_0000_0000_0200 + i as u64,
            0x2222_0000_0000_0300 + i as u64,
        ];
        i += 1;
    }
    r
}

/// Name and number of the first register that changed, if any.
fn first_difference(want: &Registers, got: &Registers) -> Option<(&'static str, u64)> {
    let mut i = 0;
    while i < 30 {
        // x19-x23 are the routine's own working registers.
        if !(19..=23).contains(&i) && want.x[i] != got.x[i] {
            return Some(("x", i as u64));
        }
        i += 1;
    }
    let mut i = 0;
    while i < 32 {
        if want.q[i] != got.q[i] {
            return Some(("q", i as u64));
        }
        i += 1;
    }
    if got.x[19] != got.x[20] {
        return Some(("x", 30));
    }
    if want.fpcr != got.fpcr {
        return Some(("fpcr", 0));
    }
    if want.fpsr != got.fpsr {
        return Some(("fpsr", 0));
    }
    None
}

/// Run the checks. Does not return: the last one is a deliberate fault.
pub fn run() -> ! {
    uart::puts("[selftest] exception entry/exit checks (irq-selftest build)\n");

    let want = pattern();
    let mut got = pattern();
    got.x = [0; 30];
    got.q = [[0; 2]; 32];
    got.fpcr = 0;
    got.fpsr = 0;
    let before = tick::timer_irqs();
    // SAFETY: both pointers are valid for the whole struct; the counter is
    // a static the interrupt handler advances.
    unsafe {
        exc_selftest_hold(&want, &mut got, tick::timer_irqs_ptr(), HOLD_IRQS);
    }
    let taken = tick::timer_irqs() - before;
    uart::puts("[selftest] registers across ");
    uart::put_dec(taken);
    uart::puts(" interrupts: ");
    match first_difference(&want, &got) {
        None if taken >= HOLD_IRQS => uart::puts("PASS\n"),
        None => uart::puts("FAIL (no interrupts were taken)\n"),
        Some((name, n)) => {
            uart::puts("FAIL (");
            uart::puts(name);
            uart::put_dec(n);
            uart::puts(" changed)\n");
        }
    }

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
