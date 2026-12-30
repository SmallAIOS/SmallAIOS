// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Writes the GPU's page tables (design decision 9). No system MMU stands
//! between the GPU and memory, so these tables are the only fence there is.
//!
//! Memory comes in as a [`Piece`], never as a number, and only as a whole. So
//! no entry can lead to memory that was not set aside for the GPU. The tables
//! are a piece themselves, which [`Tables`] keeps: the GPU cannot be given its
//! own tables.
//!
//! Five levels, pages of 4 KiB only, all in system memory and not through the
//! CPU's caches. Large pages, compression and "sparse" entries are not used.
//!
//! This file only writes. Whether the result is right says `page_walk.rs`,
//! which knows nothing of this one, and only its [`super::page_walk::Checked`]
//! gives out the address of the tables.

use super::region::{Piece, PAGE};
use super::regs;

/// How many pieces one set of tables can lead to.
pub const MOST: usize = 32;

/// What the GPU may do with memory, and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rights {
    pub write: bool,
    /// Only for the GPU's own programs, not for ours that run on it.
    pub privileged: bool,
    /// The GPU's cache may keep it.
    pub cached: bool,
}

impl Rights {
    /// For what the GPU only reads.
    pub const READ: Self = Self {
        write: false,
        privileged: false,
        cached: false,
    };
    pub const READ_WRITE: Self = Self {
        write: true,
        ..Self::READ
    };
}

/// A piece, where the GPU sees it, and what it may do there. Only
/// [`Tables::map`] makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mapping {
    place: u64,
    address: u64,
    length: u64,
    rights: Rights,
}

impl Mapping {
    /// The GPU's address for it.
    pub const fn place(&self) -> u64 {
        self.place
    }
    pub const fn address(&self) -> u64 {
        self.address
    }
    pub const fn length(&self) -> u64 {
        self.length
    }
    pub const fn rights(&self) -> Rights {
        self.rights
    }
}

const NONE: Mapping = Mapping {
    place: 0,
    address: 0,
    length: 0,
    rights: Rights::READ,
};

/// Page tables that are being written. The GPU does not know them yet.
#[derive(Debug)]
pub struct Tables {
    /// The root is its first page.
    memory: Piece,
    /// Pages of it in use.
    used: u64,
    mappings: [Mapping; MOST],
    count: usize,
}

/// First bit of the GPU's address that each directory looks at, from the root.
const DIRECTORIES: [u32; 4] = [
    regs::ROOT_SHIFT,
    regs::SECOND_SHIFT,
    regs::THIRD_SHIFT,
    regs::LAST_DIRECTORY_SHIFT,
];

/// How much of the GPU's addresses one table of pages shows.
const TABLE_SHOWS: u64 = 1 << regs::LAST_DIRECTORY_SHIFT;

const fn overlap(a: u64, a_length: u64, b: u64, b_length: u64) -> bool {
    a < b + b_length && b < a + a_length
}

/// The part that all entries have: which page, and that it is in memory.
const fn target(address: u64) -> u64 {
    address >> regs::PAGE_SHIFT << regs::ENTRY_ADDRESS_SHIFT | regs::ENTRY_IN_MEMORY
}

/// An entry that leads to another table.
pub(super) const fn directory_entry(table: u64) -> u64 {
    target(table) | regs::ENTRY_UNCACHED
}

/// An entry that leads to a page.
pub(super) const fn page_entry(address: u64, rights: Rights) -> u64 {
    let mut entry = target(address) | regs::PAGE_VALID;
    if !rights.write {
        entry |= regs::PAGE_READ_ONLY;
    }
    if rights.privileged {
        entry |= regs::PAGE_PRIVILEGED;
    }
    if !rights.cached {
        entry |= regs::ENTRY_UNCACHED;
    }
    entry
}

impl Tables {
    /// Tables that lead nowhere, in this memory. How much they need: a page
    /// for each 2 MiB of the GPU's addresses that is in use, and up to four.
    pub fn new(mut memory: Piece) -> Self {
        memory.bytes().fill(0);
        Self {
            memory,
            used: 1,
            mappings: [NONE; MOST],
            count: 0,
        }
    }

    pub(super) const fn memory(&self) -> &Piece {
        &self.memory
    }

    /// All that was asked for.
    pub fn mappings(&self) -> &[Mapping] {
        &self.mappings[..self.count]
    }

    /// Let the GPU see a whole piece at its address `place`. Refused if any of
    /// it is already in these tables, so nobody can write through one address
    /// what is read-only at another.
    ///
    /// Refused also if it asks to write memory above the region.
    ///
    /// If the tables run out of memory halfway, what was written stays, and
    /// the check afterwards refuses these tables.
    pub fn map(&mut self, piece: &Piece, place: u64, rights: Rights) -> Result<(), &'static str> {
        self.map_long(piece, place, rights, || ())
    }

    /// The same for a piece whose tables take a while: `between` is called after
    /// each table, which is one for 2 MiB.
    pub fn map_long(
        &mut self,
        piece: &Piece,
        place: u64,
        rights: Rights,
        mut between: impl FnMut(),
    ) -> Result<(), &'static str> {
        let (address, length) = (piece.address(), piece.length());
        if !place.is_multiple_of(PAGE) {
            return Err("the GPU's address is not that of a page");
        }
        if place < regs::LOWEST_PLACE_KIB << 10 {
            return Err("the GPU's lowest addresses stay empty");
        }
        if place > (1 << regs::PLACE_BITS) - length {
            return Err("the GPU has no such address");
        }
        if overlap(
            place,
            length,
            regs::SHARED_WINDOW,
            regs::WINDOWS_END - regs::SHARED_WINDOW,
        ) {
            // Shared and local memory of a kernel are there, for its own eyes.
            return Err("the compute class has its windows at the GPU's address");
        }
        if address > (1 << regs::MEMORY_BITS) - length {
            return Err("the memory lies too high for an entry");
        }
        for other in self.mappings() {
            if overlap(place, length, other.place, other.length) {
                return Err("something else is at the GPU's address");
            }
            if overlap(address, length, other.address, other.length) {
                return Err("the memory is in these tables already");
            }
        }
        if rights.write && piece.is_read_only() {
            return Err("the GPU may never write to this memory");
        }
        if self.count == MOST {
            return Err("too many pieces for one set of tables");
        }
        let mut offset = 0;
        while offset < length {
            let table = self.table_of(place + offset)?;
            let first = (place + offset) % TABLE_SHOWS;
            let last = (first + length - offset).min(TABLE_SHOWS);
            for page in (first..last).step_by(PAGE as usize) {
                let entry = page_entry(address + offset, rights);
                self.write(
                    table + (page >> regs::PAGE_SHIFT) * regs::ENTRY_BYTES,
                    entry,
                );
                offset += PAGE;
            }
            between();
        }
        self.mappings[self.count] = Mapping {
            place,
            address,
            length,
            rights,
        };
        self.count += 1;
        Ok(())
    }

    /// The table with the page at `place`. New ones on the way there if there
    /// are none.
    fn table_of(&mut self, place: u64) -> Result<u64, &'static str> {
        let mut table = 0;
        // The root's part of the address ends where the address ends.
        let mut end = regs::PLACE_BITS;
        for shift in DIRECTORIES {
            let number = (place % (1 << end)) >> shift;
            table = self.table_below(table, number, shift == regs::LAST_DIRECTORY_SHIFT)?;
            end = shift;
        }
        Ok(table)
    }

    /// Where the table is that an entry leads to. A new one if there is none.
    /// Places are bytes in the memory of the tables.
    fn table_below(&mut self, table: u64, number: u64, last: bool) -> Result<u64, &'static str> {
        // In the last directory, the other half is for larger pages.
        let at = table
            + if last {
                number * regs::LAST_DIRECTORY_ENTRY_BYTES + regs::SMALL_PAGES_HALF
            } else {
                number * regs::ENTRY_BYTES
            };
        let entry = self.read(at);
        if entry != 0 {
            let address = entry >> regs::ENTRY_ADDRESS_SHIFT << regs::PAGE_SHIFT;
            return Ok(address - self.memory.address());
        }
        let new = self.used * PAGE;
        if new >= self.memory.length() {
            return Err("no memory left for the tables");
        }
        self.used += 1;
        self.write(at, directory_entry(self.memory.address() + new));
        Ok(new)
    }

    fn entry(&mut self, at: u64) -> &mut [u8] {
        &mut self.memory.bytes()[at as usize..][..regs::ENTRY_BYTES as usize]
    }

    fn read(&mut self, at: u64) -> u64 {
        let bytes = self.entry(at).iter().rev();
        bytes.fold(0, |entry, byte| entry << 8 | u64::from(*byte))
    }

    fn write(&mut self, at: u64, entry: u64) {
        self.entry(at).copy_from_slice(&entry.to_le_bytes());
    }
}
