// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Map the GPU's register window (OpenSpec `orin-ga10b-compute-v1`, design
//! decision 6): eight empty 2 MiB entries of a level-2 table that exists.
//!
//! What the entries may be and what they become is decided and tested in
//! `smallaios_arch_nvidia::tegra234::window`. As in [`crate::one_page`],
//! entries only go from invalid to valid, which needs no TLB maintenance.

#![cfg(all(feature = "orin-gpu", target_os = "uefi"))]

use core::arch::asm;

use smallaios_arch_nvidia::tegra234::window::{plan, Plan, BLOCK, BLOCKS};

use crate::interrupts;
use crate::mmio::check_device_page;
use crate::one_page::is_writable_memory;
use crate::uefi_el1::{
    leaf_of, level_shift, Tree, DESC_ADDRESS, DESC_TABLE_OR_PAGE, DESC_VALID, TABLE_LIMITS,
};

const PAGE: u64 = 4096;

/// The live page tables, for addresses up to `highest`. Only at EL1, and only
/// in the format UEFI uses. `one_page` has the same checks; they are not
/// shared so that builds without the GPU stay as they were tested.
fn current_tree(highest: u64) -> Result<Tree, &'static str> {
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
    if (tcr >> 14) & 0b11 != 0 || !(16..=39).contains(&size) || highest >> (64 - size) != 0 {
        return Err("unexpected page table format");
    }
    Ok(Tree::new(ttbr, size))
}

/// The first of the eight entries, all eight as they are, and what to do.
///
/// # Safety
/// As for [`map`].
unsafe fn look_closely(base: u64, like: u64) -> Result<(*mut u64, Plan), &'static str> {
    check_device_page(like)?;
    let end = base + BLOCKS as u64 * BLOCK - 1;
    let tree = current_tree(end)?;
    // One level-2 table covers 1 GiB.
    if base >> level_shift(1) != end >> level_shift(1) {
        return Err("the window needs two tables");
    }
    let (mut table, mut level, mut entries) = (tree.root, tree.level, tree.entries);
    while level < 2 {
        let index = (base >> level_shift(level)) as usize & (entries - 1);
        // SAFETY: an entry of a live table.
        let desc = unsafe { (table as *const u64).wrapping_add(index).read_volatile() };
        if desc & DESC_VALID == 0 {
            return Err("the table for the window is missing");
        }
        if desc & DESC_TABLE_OR_PAGE == 0 {
            return Err("the window is part of a larger block");
        }
        if desc & TABLE_LIMITS != 0 {
            return Err("unexpected page table entry");
        }
        table = desc & DESC_ADDRESS;
        level += 1;
        entries = 512;
    }
    let first = (base >> level_shift(2)) as usize & (entries - 1);
    if first + BLOCKS > entries {
        return Err("the window does not fit the table");
    }
    let slot = (table as *mut u64).wrapping_add(first);
    // SAFETY: entries of a live table, inside it as just checked.
    let now = core::array::from_fn(|i| unsafe { slot.wrapping_add(i).read_volatile() });
    // SAFETY: the live tree.
    let what = plan(&now, base, unsafe { leaf_of(tree, like) })?;
    if what == Plan::Mapped {
        check(base)?;
    }
    Ok((slot, what))
}

/// Ask the MMU about the first and last page of every block.
fn check(base: u64) -> Result<(), &'static str> {
    for block in 0..BLOCKS as u64 {
        let start = base + block * BLOCK;
        check_device_page(start)?;
        check_device_page(start + BLOCK - PAGE)?;
    }
    Ok(())
}

/// Whether the window at `base` is mapped already. An error if it neither is
/// nor could be. Reads page table entries and changes nothing.
///
/// # Safety
/// The page tables must be UEFI's, mapped at their own addresses.
pub unsafe fn is_mapped(base: u64, like: u64) -> Result<bool, &'static str> {
    // SAFETY: as the caller promises.
    unsafe { look_closely(base, like) }.map(|(_, plan)| plan == Plan::Mapped)
}

/// Map the window at `base` to itself, as the device page `like` is mapped.
/// All or nothing. Returns whether anything was written.
///
/// # Safety
/// As for [`is_mapped`]; and `base` must be the address of 16 MiB of device
/// registers, `like` a device page in use.
pub unsafe fn map(base: u64, like: u64) -> Result<bool, &'static str> {
    // SAFETY: as the caller promises.
    let (slot, plan) = unsafe { look_closely(base, like)? };
    let Plan::Fill(entries) = plan else {
        return Ok(false);
    };
    // The eight are in one page: a table is one.
    if !is_writable_memory(slot as u64) {
        return Err("page tables not writable");
    }
    // SAFETY: all eight are invalid, and their page can be written.
    unsafe {
        for (i, entry) in entries.into_iter().enumerate() {
            slot.wrapping_add(i).write_volatile(entry);
        }
        asm!("dsb ishst", "isb", options(nostack, preserves_flags));
    }
    check(base)?;
    Ok(true)
}
