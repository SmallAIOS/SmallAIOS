// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! ARM64 SVC (Supervisor Call) handler for system calls.
//!
//! In VM mode, SmallAIOS uses the `svc` instruction for system calls.
//! The `svc #0` instruction causes a Synchronous exception at EL1.
//! The exception vector dispatches to the SVC handler.
//!
//! Calling convention:
//!   - Syscall number in X8
//!   - Arguments: X0-X5
//!   - Return value in X0
//!   - X0-X18 are caller-saved (corruptible)
//!   - X19-X29, SP, LR (X30) are callee-saved

/// SVC handler called from the exception vector table.
///
/// This function is called by the synchronous exception handler
/// when the ESR_EL1 indicates an SVC instruction (EC = 0x15).
///
/// # Arguments
/// * `regs` - Pointer to the saved register frame on the exception stack.
///
/// # Register frame layout (pushed by exception vector stub):
/// ```text
/// [sp + 0x00] X0     (arg0 / return value)
/// [sp + 0x08] X1     (arg1)
/// ...
/// [sp + 0x28] X5     (arg5)
/// [sp + 0x30] X6
/// ...
/// [sp + 0x40] X8     (syscall number)
/// ...
/// [sp + 0xF0] X30/LR
/// [sp + 0xF8] SP_EL0
/// [sp + 0x100] ELR_EL1 (return address)
/// [sp + 0x108] SPSR_EL1 (saved PSTATE)
/// ```
///
/// These 34 words are the start of the frame every exception entry saves;
/// the FP/SIMD state follows them. See [`crate::exceptions`], which owns
/// the vector table and the `sync_exception_entry` code that calls this
/// function for `svc` (exception class 0x15).
///
/// # Safety
/// Must only be called from the exception vector with a valid register frame.
#[no_mangle]
pub unsafe extern "C" fn svc_handler(regs: *mut u64) {
    // SAFETY: regs points to the exception frame saved by the vector stub.
    // The vector guarantees this pointer is valid and properly aligned.
    let regs = unsafe { core::slice::from_raw_parts_mut(regs, 34) };

    // Extract syscall number from X8 (index 8 in register frame)
    let syscall_number = regs[8] as usize;

    // Build SyscallArgs from saved registers
    let args = smallaios_kernel::syscall::SyscallArgs::new(
        syscall_number,
        [
            regs[0] as usize, // X0 = arg0
            regs[1] as usize, // X1 = arg1
            regs[2] as usize, // X2 = arg2
            regs[3] as usize, // X3 = arg3
            regs[4] as usize, // X4 = arg4
            regs[5] as usize, // X5 = arg5
        ],
    );

    // Dispatch to kernel syscall handler
    let result = smallaios_kernel::syscall::dispatch(&args);

    // Write return value back to X0 in the saved register frame
    regs[0] = result as u64;

    // Exception return (eret) will restore registers from the frame
}
