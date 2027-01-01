// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Tegra234 serial console: the Tegra Combined UART (TCU).
//!
//! The debug UART on a Jetson Orin belongs to a small always-on core, the
//! SPE. Its firmware merges the output of every processor on the chip onto
//! one wire. The CPU never touches the UART: it hands the SPE up to three
//! bytes at a time through a shared mailbox, one 32-bit register at
//! [`platform::UART_BASE`]:
//!
//! | Bits  | Meaning |
//! |-------|---------|
//! | 0-23  | up to three bytes, first byte lowest |
//! | 24-25 | how many of them are valid |
//! | 26    | flush to the wire |
//! | 31    | full: set by the CPU, cleared by the SPE once it has the data |
//!
//! Same protocol as Linux `drivers/tty/serial/tegra-tcu.c`, TF-A's SPE
//! console and NVIDIA's UEFI `TegraCombinedSerialPortLib`.
//!
//! Earlier bring-up wrote to `0x0C28_0000` and faulted. That is UARTC, the
//! physical UART behind the SPE, not the mailbox.
//!
//! ## Where output goes
//!
//! Output starts on UEFI's `con_out`. [`enable_mailbox`] moves it to the
//! mailbox, which does not depend on UEFI and so keeps working after
//! `ExitBootServices`. Without either, bytes go to a small buffer in DRAM.

#![cfg(feature = "tegra234")]

use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::boot_uefi::SYSTEM_TABLE;
use crate::platform;

const MBOX_FULL: u32 = 1 << 31;
const MBOX_FLUSH: u32 = 1 << 26;
const MBOX_COUNT_SHIFT: u32 = 24;

/// How long to wait for the SPE to empty the mailbox, as a fraction of a
/// second: 1/20 s, or 50 ms. A byte takes about 87 us on the wire at 115200
/// baud. TF-A gives up far sooner, after 0xC000 counter ticks (about 1.6 ms
/// on this board). Waiting longer costs little, because only the first byte
/// after the SPE stops answering waits at all: see [`STALLED`].
const TIMEOUT_DIVISOR: u64 = 20;

/// How long [`flush`] waits for a full mailbox, in whole seconds. Linux
/// also allows one. It is called a few times per boot, just before a step
/// that might hang, so it is worth waiting for.
const FLUSH_TIMEOUT_SECONDS: u64 = 1;

/// How long [`flush`] gives the SPE to put its queue on the wire, as a
/// fraction of a second: 1/100 s, or about 115 bytes. The SPE does not say
/// when it has finished.
const DRAIN_DIVISOR: u64 = 100;

/// The mailbox word that sends one byte.
pub(crate) const fn message(byte: u8) -> u32 {
    MBOX_FULL | MBOX_FLUSH | (1 << MBOX_COUNT_SHIFT) | byte as u32
}

const _: () = assert!(message(b'A') == 0x8500_0041);

static MAILBOX_ENABLED: AtomicBool = AtomicBool::new(false);
/// Bytes given up on because the SPE did not empty the mailbox in time.
static DROPPED: AtomicU32 = AtomicU32::new(0);

/// Printed where bytes went missing, once the SPE takes output again.
const LOST_MARKER: &[u8] = b"[lost]";

/// The SPE stopped emptying the mailbox. Until it is seen empty again,
/// bytes are dropped without waiting, so that a dead console slows the
/// kernel down once and not for every byte.
static STALLED: AtomicBool = AtomicBool::new(false);

/// Why the mailbox cannot be used.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MailboxError {
    /// The current page tables do not let us write to it. Holds `PAR_EL1`.
    NotMapped(u64),
    /// It is mapped to some other physical address. Holds `PAR_EL1`.
    WrongAddress(u64),
    /// It is mapped as cacheable or normal memory. Holds `PAR_EL1`.
    NotDevice(u64),
    /// The SPE did not take the test byte.
    NoResponse,
}

impl MailboxError {
    pub fn name(self) -> &'static str {
        match self {
            Self::NotMapped(_) => "not-mapped",
            Self::WrongAddress(_) => "wrong-address",
            Self::NotDevice(_) => "not-device-memory",
            Self::NoResponse => "no-response",
        }
    }

    /// `PAR_EL1` as it was read, or 0 if translation was not the problem.
    pub fn par(self) -> u64 {
        match self {
            Self::NotMapped(p) | Self::WrongAddress(p) | Self::NotDevice(p) => p,
            Self::NoResponse => 0,
        }
    }
}

/// Decide from a `PAR_EL1` value whether the mailbox is safe to access.
const fn check_translation(par: u64) -> Result<(), MailboxError> {
    const PA_MASK: u64 = 0x000F_FFFF_FFFF_F000;
    if par & 1 != 0 {
        return Err(MailboxError::NotMapped(par));
    }
    if par & PA_MASK != platform::UART_BASE as u64 & PA_MASK {
        return Err(MailboxError::WrongAddress(par));
    }
    // Memory attributes are in MAIR format: a zero high nibble is Device.
    if (par >> 60) != 0 {
        return Err(MailboxError::NotDevice(par));
    }
    Ok(())
}

const _: () = {
    assert!(check_translation(platform::UART_BASE as u64).is_ok());
    assert!(check_translation(platform::UART_BASE as u64 | 1).is_err());
    assert!(check_translation(0x0C28_0000).is_err());
    assert!(check_translation(platform::UART_BASE as u64 | (0xFF << 56)).is_err());
};

/// Ask the MMU how it would translate a write to the mailbox. This does
/// not access the mailbox and cannot fault.
fn translate_mailbox() -> u64 {
    let va = platform::UART_BASE as u64;
    let par: u64;
    // SAFETY: address translation instructions only write PAR_EL1. The
    // EL2 form is used only at EL2, where it is defined.
    unsafe {
        let el: u64;
        asm!("mrs {}, CurrentEL", out(reg) el, options(nomem, nostack, preserves_flags));
        if (el >> 2) & 3 == 2 {
            asm!("at s1e2w, {}", in(reg) va, options(nostack, preserves_flags));
        } else {
            asm!("at s1e1w, {}", in(reg) va, options(nostack, preserves_flags));
        }
        asm!("isb", "mrs {}, par_el1", out(reg) par, options(nostack, preserves_flags));
    }
    par
}

fn counter() -> u64 {
    let v: u64;
    // SAFETY: reading the virtual counter has no side effects.
    unsafe { asm!("isb", "mrs {}, cntvct_el0", out(reg) v, options(nostack, preserves_flags)) };
    v
}

fn counter_frequency() -> u64 {
    let v: u64;
    // SAFETY: reading the counter frequency has no side effects.
    unsafe { asm!("mrs {}, cntfrq_el0", out(reg) v, options(nomem, nostack, preserves_flags)) };
    v
}

/// Wait for the SPE to empty the mailbox. `false` if it takes too long.
///
/// # Safety
/// The mailbox must be mapped as device memory.
unsafe fn wait_empty() -> bool {
    let limit = if STALLED.load(Ordering::Relaxed) {
        0
    } else {
        counter_frequency() / TIMEOUT_DIVISOR
    };
    unsafe { wait_empty_for(limit) }
}

/// Wait up to `limit` counter ticks, stalled or not.
///
/// # Safety
/// As for [`wait_empty`].
unsafe fn wait_empty_for(limit: u64) -> bool {
    let mbox = platform::UART_BASE as *const u32;
    let start = counter();
    while unsafe { core::ptr::read_volatile(mbox) } & MBOX_FULL != 0 {
        if counter().wrapping_sub(start) >= limit {
            STALLED.store(true, Ordering::Relaxed);
            return false;
        }
        core::hint::spin_loop();
    }
    if STALLED.load(Ordering::Relaxed) {
        STALLED.store(false, Ordering::Relaxed);
        for &byte in LOST_MARKER {
            // The flag is clear now, so this does not come back here
            // unless the SPE stalls again, and then it gives up.
            if !unsafe { mailbox_putc(byte) } {
                return false;
            }
        }
        return unsafe { wait_empty() };
    }
    true
}

/// Send one byte. `false` if the mailbox stayed full; the byte is lost.
///
/// # Safety
/// The mailbox must be mapped as device memory.
unsafe fn mailbox_putc(byte: u8) -> bool {
    unsafe {
        if !wait_empty() {
            return false;
        }
        core::ptr::write_volatile(platform::UART_BASE as *mut u32, message(byte));
    }
    true
}

/// Move console output from UEFI to the mailbox, if the mailbox works.
///
/// Checks the translation first, so a mailbox UEFI did not map is an error
/// and not a fault, then sends a newline and waits for the SPE to take it.
/// On error, output stays where it was. Does nothing the second time.
///
/// The check cannot tell whether anything answers at the address. Firmware
/// may map a whole region as device memory (QEMU's does), and then the
/// access itself faults. Hence the safety requirement.
///
/// # Safety
/// The machine must be a Tegra234. Elsewhere the address belongs to
/// something else.
pub unsafe fn enable_mailbox() -> Result<(), MailboxError> {
    if MAILBOX_ENABLED.load(Ordering::Relaxed) {
        return Ok(());
    }
    check_translation(translate_mailbox())?;
    // SAFETY: just checked that it is mapped as device memory.
    if !unsafe { mailbox_putc(b'\n') && wait_empty() } {
        return Err(MailboxError::NoResponse);
    }
    MAILBOX_ENABLED.store(true, Ordering::Relaxed);
    Ok(())
}

/// Wait for the mailbox to empty, then give the SPE time to send what it
/// has queued. Does nothing while output still goes through UEFI.
pub fn flush() {
    if !MAILBOX_ENABLED.load(Ordering::Relaxed) {
        return;
    }
    // SAFETY: `enable_mailbox` checked the mapping. A mailbox that is known
    // to be stuck gets no second long wait: a power-off may depend on this.
    if STALLED.load(Ordering::Relaxed) && !unsafe { wait_empty() } {
        return;
    }
    // SAFETY: as above.
    if !unsafe { wait_empty_for(counter_frequency() * FLUSH_TIMEOUT_SECONDS) } {
        return;
    }
    let start = counter();
    let limit = counter_frequency() / DRAIN_DIVISOR;
    while counter().wrapping_sub(start) < limit {
        core::hint::spin_loop();
    }
}

/// How many bytes were lost to mailbox timeouts.
pub fn dropped() -> u32 {
    DROPPED.load(Ordering::Relaxed)
}

/// Where bytes go when there is no console at all.
const DIAG_BUF_SIZE: usize = 1024;

#[repr(C, align(8))]
struct DiagBuf {
    cursor: usize,
    bytes: [u8; DIAG_BUF_SIZE],
}

static mut DIAG_BUF: DiagBuf = DiagBuf {
    cursor: 0,
    bytes: [0; DIAG_BUF_SIZE],
};

/// Write one byte. Never blocks for more than the mailbox timeout.
pub fn putc(byte: u8) {
    if MAILBOX_ENABLED.load(Ordering::Relaxed) {
        // SAFETY: `enable_mailbox` checked the mapping.
        if !unsafe { mailbox_putc(byte) } {
            // Single core: a plain load and store is enough.
            DROPPED.store(dropped().saturating_add(1), Ordering::Relaxed);
        }
        return;
    }
    // SAFETY: single-threaded. SYSTEM_TABLE is null, or the table UEFI gave
    // `efi_main` with boot services still running.
    unsafe {
        let st = SYSTEM_TABLE;
        if !st.is_null() {
            let con_out = (*st).con_out;
            if !con_out.is_null() {
                // One UCS-2 character and its terminator.
                let s: [u16; 2] = [byte as u16, 0];
                let _ = ((*con_out).output_string)(con_out, s.as_ptr());
                return;
            }
        }
        let buf = &raw mut DIAG_BUF;
        let cursor = (*buf).cursor;
        if cursor < DIAG_BUF_SIZE {
            (*buf).bytes[cursor] = byte;
            (*buf).cursor = cursor + 1;
        }
    }
}

/// Nothing to do: the SPE firmware has already set up the UART.
pub fn init() {}
