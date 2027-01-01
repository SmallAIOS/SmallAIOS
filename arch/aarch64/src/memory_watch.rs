// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Does anybody still write to memory after UEFI? (OpenSpec
//! `orin-ethernet-rtl8168-v1`, design D2.) Only in `memory-watch` builds: the
//! probe that keeps the port on, and the one it is compared with.
//!
//! The kernel gives its heap free memory only (`boot_uefi.rs`), so a device
//! that UEFI left running writes into UEFI's old buffers, which nobody uses.
//! But that is a hope until someone looks. So right after leaving UEFI this
//! takes a sum of each page that UEFI did not leave free, and compares: when
//! the kernel is up, after the probe's ten seconds, and after five minutes.
//!
//! Reads memory and cleans caches. Touches no device register.
//!
//! Not seen: what was written before the first sum, in the pages the kernel
//! itself changes (page tables, stack), in free memory outside the probe's
//! pattern, in the kernel, and in memory that UEFI calls reserved. The
//! contents are never printed: they may be someone's network traffic.

#![cfg(all(feature = "memory-watch", target_os = "uefi"))]

use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};

use smallaios_kernel::tegra234::page_watch::{sum, Count, Watch, PAGE_BYTES, PAGE_WORDS};

use crate::boot_uefi::final_memory_map;
use crate::marked_read::{self, NoAnswer, Width};
use crate::pcie_probe::{pump, show, to_memory};
use crate::uefi::SystemTable;
use crate::uefi_el1::{leaf_of, Tree, DESC_ADDRESS, DESC_TABLE_OR_PAGE, DESC_VALID};
use crate::{cooling, interrupts, pcie_firmware, tick, uart};

/// Room for 2 GiB. The Orin has 0.3 GiB that is not free, and a model.
const MOST_PAGES: usize = 1 << 19;
static mut SUMS: [u64; MOST_PAGES] = [0; MOST_PAGES];

/// UEFI's table of tables. It stays where it is after leaving UEFI.
static TABLE: AtomicU64 = AtomicU64::new(0);
/// The stack pointer when the sums were taken.
static STACK: AtomicU64 = AtomicU64::new(0);
/// The chip's command register after leaving UEFI, or [`NOT_READ`].
static COMMAND: AtomicU32 = AtomicU32::new(NOT_READ);
const NOT_READ: u32 = u32::MAX;
static OVER: AtomicBool = AtomicBool::new(true);

/// How far the stack may reach from there, to lower and higher addresses.
const STACK_BELOW: u64 = 128 * 1024;
const STACK_ABOVE: u64 = 16 * 1024;
/// When the last look comes.
const LAST_LOOK_MS: u64 = 300_000;
/// How many changed places are printed.
const MOST_LINES: u32 = 24;
/// Aborts, and pages that did not answer, since leaving UEFI.
static NOTES: AtomicU32 = AtomicU32::new(0);
/// How many of them are printed.
const MOST_NOTES: u32 = 24;
/// How often a page is read again because of an abort.
const TRIES: u32 = 4;

/// Say which image this is, and remember what is needed later.
///
/// # Safety
/// Boot services must be running.
pub unsafe fn before_exit(system_table: *const SystemTable) {
    TABLE.store(system_table as u64, Relaxed);
    #[cfg(not(feature = "pcie-keep"))]
    line("COMPARISON BUILD: memory is watched, and no ACPI entry is installed");
}

/// Take the sums. Call right after leaving UEFI, before anything else uses
/// memory. Takes some tenths of a second.
#[inline(never)]
pub fn start() {
    let sp: u64;
    // SAFETY: reads the stack pointer.
    unsafe { asm!("mov {}, sp", out(reg) sp, options(nomem, nostack, preserves_flags)) };
    STACK.store(sp, Relaxed);
    next("taking sums over UEFI's old memory");
    note_old_abort();
    let began = cooling::counter();
    let count = watch().start(final_memory_map(), read_page);
    let took = cooling::counter().wrapping_sub(began);
    note_old_abort();
    let Count {
        watched,
        unreadable,
        too_many,
    } = count;
    uart::puts("[watch] sums over UEFI's old memory, pages: ");
    uart::put_dec(watched);
    uart::puts(", ms: ");
    uart::put_dec(took * 1000 / cooling::frequency().max(1));
    uart::puts(", not readable: ");
    uart::put_dec(unreadable);
    uart::puts(", no room for: ");
    uart::put_dec(too_many);
    uart::puts("\n");
}

/// Say what comes next, and wait until it is out: should it never end, this
/// is the last line on serial.
pub fn next(what: &str) {
    uart::puts(">> [watch] ");
    uart::puts(what);
    uart::puts("\n");
    uart::flush();
}

/// The first look, with the kernel up and the probe not begun.
pub fn kernel_is_up() {
    next("reading UEFI's table and the page tables");
    show_entry();
    leave_out_ours();
    look("since leaving UEFI");
}

/// Take an abort that is there already, so that no page is blamed for it.
/// Before and after each pass: the last page's may come after its sum.
fn note_old_abort() {
    #[cfg(feature = "pcie-probe-test")]
    if crate::pcie_test::hides_abort_from_watch() {
        return;
    }
    if let Some(syndrome) = marked_read::take_pending() {
        note("an abort was pending", syndrome, None);
    }
}

/// Print an error. With the ports left on, a late one from the bus is what
/// this boot is there to show.
fn note(what: &str, syndrome: u64, page: Option<u64>) {
    let before = NOTES.fetch_add(1, Relaxed);
    if before > MOST_NOTES {
        return;
    }
    if before == MOST_NOTES {
        return line("NOTE: more errors like these, not printed");
    }
    uart::puts("[watch] NOTE: ");
    uart::puts(what);
    show(", syndrome", syndrome);
    if let Some(page) = page {
        show(", page @", page);
    }
    uart::puts("\n");
}

/// Called with what the chip's command register holds after leaving UEFI.
pub fn note_command(command: u8) {
    COMMAND.store(command as u32, Relaxed);
}

/// The second look, after the probe's wait.
pub fn probe_is_done() {
    uart::puts("[watch] the chip after leaving UEFI: ");
    match COMMAND.load(Relaxed) {
        NOT_READ => uart::puts("not read, so its receiver and transmitter are not known\n"),
        command => {
            let (receives, transmits) = smallaios_kernel::tegra234::pcie::running(command as u8);
            uart::puts(match (receives, transmits) {
                (false, false) => "receiver off, transmitter off\n",
                (true, false) => "receiver STILL ON, transmitter off\n",
                (false, true) => "receiver off, transmitter STILL ON\n",
                (true, true) => "receiver STILL ON, transmitter STILL ON\n",
            });
        }
    }
    look("while the probe ran");
    line("the last look comes five minutes after the first tick. Leave the board on");
    OVER.store(false, Relaxed);
}

/// The last look. Call from the idle loop.
pub fn poll() {
    if OVER.load(Relaxed) || tick::uptime_ms() < last_look_ms() {
        return;
    }
    OVER.store(true, Relaxed);
    look("until now");
    line("done. Switch off after three more heartbeats");
}

fn last_look_ms() -> u64 {
    #[cfg(feature = "pcie-probe-test")]
    if crate::cooling_test::has("watch-soon") {
        return 15_000;
    }
    LAST_LOOK_MS
}

/// Whether the ACPI entry is in UEFI's table now that UEFI is gone.
fn show_entry() {
    let table = TABLE.load(Relaxed) as *const SystemTable;
    if table.is_null() {
        return;
    }
    // SAFETY: UEFI's table stays after leaving UEFI, in memory that is not
    // free, and lists its entries.
    let (count, first) = unsafe { pcie_firmware::acpi_entries(table) };
    uart::puts("[watch] ACPI entries in UEFI's table after leaving it: ");
    uart::put_dec(count);
    uart::puts("\n");
    #[cfg(feature = "pcie-keep")]
    crate::pcie_keep::after_exit(count, first as u64);
    #[cfg(not(feature = "pcie-keep"))]
    let _ = first;
}

fn watch() -> Watch<'static> {
    let sums = &raw mut SUMS;
    // SAFETY: one CPU, and no interrupt handler comes here. Each caller is
    // done with it before the next one asks.
    Watch::new(unsafe { &mut *sums })
}

/// The sum of the page at `address` as memory has it, or `None` if it is not
/// mapped as ordinary memory at its own address, or does not answer.
fn read_page(address: u64) -> Option<u64> {
    if !is_memory(address) || !may_be_used(address) {
        return None;
    }
    // Should a page still fault, this one read survives it. The rest of the
    // page is mapped by the same entry. An abort may come from anywhere, so it
    // is no reason to give up the page: read again.
    let mut tries = 0;
    loop {
        // SAFETY: ordinary memory, where reading has no effect.
        match unsafe { marked_read::read(address, Width::Word) } {
            Ok(_) => break,
            Err(NoAnswer::Fault { syndrome, .. }) => {
                note("a page does not answer", syndrome, Some(address));
                return None;
            }
            Err(NoAnswer::Abort { syndrome }) => {
                note("an abort came during the pass", syndrome, Some(address));
            }
        }
        tries += 1;
        if tries == TRIES {
            return None;
        }
    }
    // SAFETY: mapped and readable, as just checked. Cleaning changes no
    // content, and reading has no effect on ordinary memory.
    unsafe {
        to_memory(address, PAGE_BYTES);
        let first = address as *const u64;
        Some(sum((0..PAGE_WORDS).map(|i| first.add(i).read_volatile())))
    }
}

/// As `mmio::translate`, but for a read: some of UEFI's pages are read-only.
fn is_memory(va: u64) -> bool {
    let par: u64;
    // SAFETY: address translation instructions only write PAR_EL1. The EL2
    // form is used only at EL2, where it is defined.
    unsafe {
        if interrupts::current_el() == 2 {
            asm!("at s1e2r, {}", in(reg) va, options(nostack, preserves_flags));
        } else {
            asm!("at s1e1r, {}", in(reg) va, options(nostack, preserves_flags));
        }
        asm!("isb", "mrs {}, par_el1", out(reg) par, options(nostack, preserves_flags));
    }
    par & 1 == 0 && par & DESC_ADDRESS == va & DESC_ADDRESS && par >> 60 != 0
}

/// UEFI takes a page away by clearing its access flag, for example the one
/// below its stack. The MMU need not mention that when asked (QEMU's does
/// not), so look at the entry itself.
fn may_be_used(va: u64) -> bool {
    const ACCESSED: u64 = 1 << 10;
    // SAFETY: the live page tables, which are mapped one to one.
    live_tree().is_some_and(|tree| unsafe { leaf_of(tree, va) } & ACCESSED != 0)
}

/// The kernel uses UEFI's stack and changes UEFI's page tables.
fn leave_out_ours() {
    let stack = STACK.load(Relaxed);
    let stack = stack.saturating_sub(STACK_BELOW)..stack.saturating_add(STACK_ABOVE);
    let on_stack = watch().leave_out(final_memory_map(), |page| stack.contains(&page));
    let mut tables = 0;
    if let Some(tree) = live_tree() {
        // SAFETY: the live page tables, which are UEFI's and mapped one to
        // one.
        unsafe {
            each_table(tree.root, tree.level, tree.entries, &mut |table| {
                tables += watch().leave_out(final_memory_map(), |page| page == table);
            })
        };
    }
    uart::puts("[watch] not watched, because the kernel writes there: page tables ");
    uart::put_dec(tables);
    uart::puts(", pages around the stack ");
    uart::put_dec(on_stack);
    uart::puts("\n");
}

fn live_tree() -> Option<Tree> {
    let (ttbr, tcr): (u64, u64);
    // SAFETY: reading these registers has no side effects, and those of EL2
    // are read only there.
    unsafe {
        if interrupts::current_el() == 2 {
            asm!("mrs {}, ttbr0_el2", "mrs {}, tcr_el2", out(reg) ttbr, out(reg) tcr,
                 options(nomem, nostack, preserves_flags))
        } else {
            asm!("mrs {}, ttbr0_el1", "mrs {}, tcr_el1", out(reg) ttbr, out(reg) tcr,
                 options(nomem, nostack, preserves_flags))
        }
    };
    let size = tcr & 0x3F;
    ((tcr >> 14) & 0b11 == 0 && (16..=39).contains(&size)).then(|| Tree::new(ttbr, size))
}

/// Visit every table of the tree.
///
/// # Safety
/// `table` must be a live table at `level`, mapped at its own address.
unsafe fn each_table(table: u64, level: u32, entries: usize, visit: &mut impl FnMut(u64)) {
    visit(table);
    if level == 3 {
        return;
    }
    for i in 0..entries {
        // SAFETY: as the caller promises.
        let entry = unsafe { (table as *const u64).add(i).read_volatile() };
        if entry & DESC_VALID != 0 && entry & DESC_TABLE_OR_PAGE != 0 {
            // SAFETY: a valid entry that points on points to a table.
            unsafe { each_table(entry & DESC_ADDRESS, level + 1, 512, visit) };
        }
    }
}

fn look(when: &str) {
    #[cfg(feature = "pcie-probe-test")]
    crate::pcie_test::spoil_old_memory(when);
    next("comparing UEFI's old memory");
    note_old_abort();
    let (mut pages, mut lines, mut looked) = (0u64, 0u32, 0u32);
    // Changed pages side by side, not printed yet: type, first, end.
    let mut run = (0, 0, 0);
    let mut flush = |(kind, first, end): (u32, u64, u64)| {
        if first == end {
            return;
        }
        if lines < MOST_LINES {
            show("[watch]   CHANGED @", first);
            uart::puts(" pages ");
            uart::put_dec((end - first) / PAGE_BYTES);
            uart::puts(" type ");
            uart::put_dec(kind as u64);
            uart::puts("\n");
        }
        lines += 1;
    };
    watch().look(
        final_memory_map(),
        |address| {
            // The timer, the fan and the temperature do not wait.
            looked += 1;
            if looked % 4096 == 0 {
                pump();
            }
            read_page(address)
        },
        |kind, address| {
            pages += 1;
            if run.0 == kind && run.2 == address {
                run.2 += PAGE_BYTES;
            } else {
                flush(run);
                run = (kind, address, address + PAGE_BYTES);
            }
        },
    );
    flush(run);
    note_old_abort();
    uart::puts("[watch] UEFI's old memory ");
    uart::puts(when);
    if pages == 0 {
        uart::puts(": intact\n");
    } else {
        uart::puts(": CHANGED, pages: ");
        uart::put_dec(pages);
        uart::puts(", places: ");
        uart::put_dec(lines as u64);
        uart::puts("\n");
    }
}

fn line(text: &str) {
    uart::puts("[watch] ");
    uart::puts(text);
    uart::puts("\n");
}
