// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The arithmetic for mapping the GPU's register window: eight entries of
//! 2 MiB in a level-2 table of 4 KiB granule that exists already.
//!
//! All eight are looked at before any is written. Reading and writing them,
//! and asking the MMU, is `arch/aarch64/src/gpu_window.rs`.

use super::regs::WINDOW_SIZE;

pub const BLOCK: u64 = 1 << 21;
pub const BLOCKS: usize = (WINDOW_SIZE / BLOCK) as usize;
const _: () = assert!(BLOCKS as u64 * BLOCK == WINDOW_SIZE && BLOCKS == 8);

const VALID: u64 = 1 << 0;
/// In a valid level-2 entry: points to a table. In a page entry always set.
const TABLE_OR_PAGE: u64 = 1 << 1;
const NOT_GLOBAL: u64 = 1 << 11;
const CONTIGUOUS: u64 = 1 << 52;
const PRIVILEGED_NEVER_EXECUTE: u64 = 1 << 53;
const NEVER_EXECUTE: u64 = 1 << 54;
/// Address bits of any entry, those below a block included.
const ADDRESS: u64 = (1 << 48) - (1 << 12);

/// What to do about the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// All eight entries map it already. Whether as device memory, the MMU
    /// must say.
    Mapped,
    /// All eight are empty: write these.
    Fill([u64; BLOCKS]),
}

/// Look at the eight entries for the window at `base`. `like` is the entry,
/// of any level, that maps a device page in use.
pub fn plan(entries: &[u64; BLOCKS], base: u64, like: u64) -> Result<Plan, &'static str> {
    if !base.is_multiple_of(BLOCK) || base & !ADDRESS != 0 {
        return Err("the window does not start on a 2 MiB boundary");
    }
    let empty = entries.iter().filter(|e| **e & VALID == 0).count();
    if empty == BLOCKS {
        if like & VALID == 0 || like & (NOT_GLOBAL | CONTIGUOUS) != 0 {
            return Err("unexpected attributes of the device page to go by");
        }
        let attributes = like & !ADDRESS & !TABLE_OR_PAGE;
        return Ok(Plan::Fill(core::array::from_fn(|i| {
            attributes | NEVER_EXECUTE | PRIVILEGED_NEVER_EXECUTE | (base + i as u64 * BLOCK)
        })));
    }
    if empty != 0 {
        return Err("part of the window is mapped");
    }
    for (i, entry) in entries.iter().enumerate() {
        if entry & TABLE_OR_PAGE != 0 {
            return Err("part of the window has a finer table");
        }
        if entry & ADDRESS != base + i as u64 * BLOCK {
            return Err("part of the window is mapped to another address");
        }
    }
    Ok(Plan::Mapped)
}
