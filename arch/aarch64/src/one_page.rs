// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Map one page of device registers that UEFI left out.
//!
//! The kernel runs on UEFI's page tables, which map what UEFI's own drivers
//! use. This adds a single 4 KiB page at its own address, and only where
//! there is nothing yet: an entry goes from invalid to valid, which needs no
//! TLB maintenance, because the CPU does not cache invalid entries. An entry
//! that exists is never changed.
//!
//! The page gets the attributes of another device page, one that is known to
//! work, so nothing here has to know how UEFI numbers its memory types.

#![cfg(all(feature = "uefi", target_os = "uefi"))]

use core::arch::asm;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

use crate::interrupts;
use crate::mmio::{check_device_page, translate};
use crate::uefi_el1::{
    leaf_of, level_shift, Tree, DESC_ADDRESS, DESC_TABLE_OR_PAGE, DESC_VALID, LEAF_CONTIGUOUS,
    LEAF_NOT_GLOBAL, LEAF_PXN, LEAF_XN, TABLE_LIMITS,
};

/// New tables: at most one for level 2 and one for level 3.
#[repr(C, align(4096))]
struct Tables(UnsafeCell<[[u64; 512]; 2]>);

// SAFETY: each pair is used once, guarded by `USED` or `MORE_USED`.
unsafe impl Sync for Tables {}

static TABLES: Tables = Tables(UnsafeCell::new([[0; 512]; 2]));
static USED: AtomicBool = AtomicBool::new(false);

/// Whether `va` is mapped at its own address as ordinary cached memory that
/// may be written.
pub(crate) fn is_writable_memory(va: u64) -> bool {
    let par = translate(va);
    par & 1 == 0 && par & DESC_ADDRESS == va & DESC_ADDRESS && par >> 56 == 0xFF
}

/// A last-level entry for the page at `va`, with the attributes of `leaf`.
const fn page_like(leaf: u64, va: u64) -> Option<u64> {
    if leaf & DESC_VALID == 0 || leaf & (LEAF_NOT_GLOBAL | LEAF_CONTIGUOUS) != 0 {
        return None;
    }
    Some(leaf & !DESC_ADDRESS | va & DESC_ADDRESS | LEAF_XN | LEAF_PXN | DESC_TABLE_OR_PAGE)
}

const _: () = {
    // A 2 MiB block of device memory: accessed, attribute index 0.
    const BLOCK: u64 = 0x0060_0000_0320_0401;
    assert!(matches!(
        page_like(BLOCK, 0x039C_0123),
        Some(0x0060_0000_039C_0403)
    ));
    assert!(page_like(0, 0x039C_0000).is_none());
    assert!(page_like(BLOCK | LEAF_CONTIGUOUS, 0x039C_0000).is_none());
};

/// The body of [`map_like`]. `$tables` is the address of two new tables and
/// `$used` says, and notes, whether they were used before. A macro, so that
/// [`map_like`] stays, instruction for instruction, what it was before
/// [`map_one_more`] came.
macro_rules! map_like {
    ($va:ident, $like:ident, $tables:expr, $used:expr) => {{
        if check_device_page($va).is_ok() {
            return Ok(0);
        }
        check_device_page($like)?;
        if interrupts::current_el() != 1 {
            return Err("not at EL1");
        }
        let (ttbr, tcr): (u64, u64);
        // SAFETY: reading these registers has no side effects.
        unsafe {
            asm!("mrs {}, ttbr0_el1", "mrs {}, tcr_el1", out(reg) ttbr, out(reg) tcr,
                 options(nomem, nostack, preserves_flags))
        };
        let size = tcr & 0x3F;
        if (tcr >> 14) & 0b11 != 0 || !(16..=39).contains(&size) || $va >> (64 - size) != 0 {
            return Err("unexpected page table format");
        }
        let tree = Tree::new(ttbr, size);
        // SAFETY: the live tree, as the caller promises.
        let entry =
            page_like(unsafe { leaf_of(tree, $like) }, $va).ok_or("unexpected page attributes")?;

        // Down to the hole.
        let (mut table, mut level, mut entries) = (tree.root, tree.level, tree.entries);
        let hole = loop {
            let index = ($va >> level_shift(level)) as usize & (entries - 1);
            let slot = (table as *mut u64).wrapping_add(index);
            // SAFETY: an entry of a live table.
            let desc = unsafe { slot.read_volatile() };
            if desc & DESC_VALID == 0 {
                break slot;
            }
            if level == 3 || desc & DESC_TABLE_OR_PAGE == 0 {
                return Err("mapped, but not as device memory");
            }
            if desc & TABLE_LIMITS != 0 {
                return Err("unexpected page table entry");
            }
            table = desc & DESC_ADDRESS;
            level += 1;
            entries = 512;
        };
        if level == 0 {
            return Err("too much is missing");
        }
        let tables = $tables;
        if !is_writable_memory(hole as u64) || !is_writable_memory(tables) {
            return Err("page tables not writable");
        }
        if $used {
            return Err("only one page can be added");
        }

        // From the last level up, so that the live tree changes last and at once.
        let mut desc = entry;
        for (i, below) in (level + 1..=3).rev().enumerate() {
            let new = tables + 4096 * i as u64;
            let index = ($va >> level_shift(below)) as usize & 511;
            // SAFETY: our own table, not in use yet. `level` is at least 1, so
            // there are at most two.
            unsafe { (new as *mut u64).wrapping_add(index).write_volatile(desc) };
            desc = new | DESC_TABLE_OR_PAGE | DESC_VALID;
        }
        // SAFETY: `hole` was invalid and is writable. The new tables are
        // complete before the CPU can find them.
        unsafe {
            asm!("dsb ishst", options(nostack, preserves_flags));
            hole.write_volatile(desc);
            asm!("dsb ishst", "isb", options(nostack, preserves_flags));
        }
        check_device_page($va)?;
        Ok(3 - level)
    }};
}

/// Map the page at `va` to itself, as `like` is mapped. Works once per boot,
/// and only at EL1. Returns how many tables that took.
///
/// # Safety
/// `va` must be the address of device registers, `like` a device page in
/// use. The page tables must be UEFI's, mapped at their own addresses.
pub unsafe fn map_like(va: u64, like: u64) -> Result<u32, &'static str> {
    map_like!(va, like, TABLES.0.get() as u64, USED.swap(true, Relaxed))
}

/// More pages for the stages that read the board's rates and its power
/// sensor: the CPU's rate registers, the pins and the I2C controller.
#[cfg(feature = "orin-rates")]
static MORE: [Tables; MORE_PAGES] = [const { Tables(UnsafeCell::new([[0; 512]; 2])) }; MORE_PAGES];
#[cfg(feature = "orin-rates")]
const MORE_PAGES: usize = 6;
#[cfg(feature = "orin-rates")]
static MORE_USED: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// As [`map_like`], for up to six further pages in a boot.
///
/// # Safety
/// As for [`map_like`]. Not from two places at once.
#[cfg(feature = "orin-rates")]
pub unsafe fn map_one_more(va: u64, like: u64) -> Result<u32, &'static str> {
    let next = MORE_USED.load(Relaxed);
    let Some(more) = MORE.get(next) else {
        return if check_device_page(va).is_ok() {
            Ok(0)
        } else {
            Err("no more pages can be added")
        };
    };
    map_like!(va, like, more.0.get() as u64, {
        MORE_USED.store(next + 1, Relaxed);
        false
    })
}
