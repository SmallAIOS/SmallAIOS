// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Reads finished page tables from memory, as the GPU will, and says what
//! memory they lead to.
//!
//! It gets no value from `page_tables.rs`: it states the format itself, in
//! decimal, as NVIDIA's driver and manuals have it (`sources.md` of OpenSpec
//! `orin-ga10b-compute-v1`), and follows the addresses that it finds. So a
//! slip in the one is not repeated in the other. The builder only tells which
//! memory it was asked for, and that must be what the walk finds: each page at
//! its place, with its rights, none missing and none more.
//!
//! **Every bit of the tables' memory is judged.** It is as it must be, or zero.
//! That refuses also what the GPU would pass over, such as an entry that is not
//! valid but not empty. Large pages count as wrong, too: one bit turns an entry
//! that leads to a table into a page that holds the tables themselves.
//!
//! [`Checked`] is the only thing that gives out the address of the tables, and
//! holds them: nothing can write them from then on.

use core::fmt;

use super::page_tables::{Mapping, Rights, Tables, MOST};
use super::region::{Ours, View};

/// What is wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wrong {
    pub what: &'static str,
    /// Address of the entry or byte in the tables.
    pub at: u64,
    /// The first address of the GPU's that it is about.
    pub place: u64,
    /// The memory that the entry leads to.
    pub memory: Option<u64>,
}

impl fmt::Display for Wrong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            what, at, place, ..
        } = self;
        write!(f, "{what}: table entry at {at:#x}, GPU address {place:#x}")?;
        if let Some(memory) = self.memory {
            write!(f, ", memory {memory:#x}")?;
        }
        Ok(())
    }
}

/// Memory that lies in one row for the GPU and for us, with the same rights.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    pub place: u64,
    pub memory: u64,
    pub length: u64,
    pub rights: Rights,
}

impl fmt::Display for Run {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Rights {
            write,
            privileged,
            cached,
        } = self.rights;
        write!(
            f,
            "GPU address {:#x}: memory {:#x} to {:#x}, {}{}{}",
            self.place,
            self.memory,
            self.memory + self.length,
            if write { "read and write" } else { "read only" },
            if privileged { ", privileged" } else { "" },
            if cached { ", cached" } else { "" },
        )
    }
}

/// Tables that lead to all that was asked for, and to nothing else.
#[derive(Debug)]
pub struct Checked {
    tables: Tables,
}

impl Checked {
    /// Look at finished tables. `clean` must clean and invalidate, so that
    /// this sees what the GPU will.
    pub fn new(tables: Tables, clean: impl FnOnce(Ours)) -> Result<Self, Wrong> {
        Self::new_long(tables, clean, || ())
    }

    /// The same for tables that take a while: `between` is called after each
    /// 2 MiB of what they show.
    pub fn new_long(
        tables: Tables,
        clean: impl FnOnce(Ours),
        mut between: impl FnMut(),
    ) -> Result<Self, Wrong> {
        clean(tables.memory().memory());
        let checked = Self { tables };
        let wanted = checked.tables.mappings();
        compare_long(checked.view(), checked.address(), wanted, &mut between)?;
        Ok(checked)
    }

    /// Address of the root, for the GPU. The tables start with it.
    pub const fn address(&self) -> u64 {
        self.tables.memory().address()
    }

    /// Their memory, to look at it again.
    pub(super) const fn memory(&self) -> Ours {
        self.tables.memory().memory()
    }

    /// Read the tables once more, and give out all memory that they lead to,
    /// in the order of the GPU's addresses.
    pub fn list(&self, mut each: impl FnMut(Run)) -> Result<(), Wrong> {
        let mut last: Option<Run> = None;
        walk(self.view(), self.address(), |page| {
            if let Some(run) = &mut last {
                let follows = run.place + run.length == page.place
                    && run.memory + run.length == page.memory
                    && run.rights == page.rights;
                if follows {
                    run.length += page.length;
                    return Ok(());
                }
                each(*run);
            }
            last = Some(page);
            Ok(())
        })?;
        last.into_iter().for_each(each);
        Ok(())
    }

    const fn view(&self) -> View<'_> {
        self.tables.memory().view()
    }
}

/// Walk, and compare each page with what was asked for.
#[cfg(test)]
pub(super) fn compare(tables: View<'_>, start: u64, wanted: &[Mapping]) -> Result<(), Wrong> {
    compare_long(tables, start, wanted, &mut || ())
}

fn compare_long(
    tables: View<'_>,
    start: u64,
    wanted: &[Mapping],
    between: &mut impl FnMut(),
) -> Result<(), Wrong> {
    let mut found = [0; MOST];
    walk(tables, start, |page| {
        if page.place.is_multiple_of(2 << 20) {
            between();
        }
        let of = wanted
            .iter()
            .zip(&mut found)
            .find(|(w, _)| page.place >= w.place() && page.place - w.place() < w.length());
        let Some((wanted, found)) = of else {
            return Err("nothing was asked for there");
        };
        if page.memory != wanted.address() + (page.place - wanted.place()) {
            return Err("it leads to other memory than was asked for");
        }
        if page.rights != wanted.rights() {
            return Err("it gives other rights than were asked for");
        }
        // The walk goes upwards, so no place comes twice.
        *found += page.length;
        Ok(())
    })?;
    match wanted.iter().zip(found).find(|(w, f)| *f != w.length()) {
        None => Ok(()),
        Some((missing, _)) => Err(Wrong {
            what: "part of what was asked for is missing",
            at: start,
            place: missing.place(),
            memory: Some(missing.address()),
        }),
    }
}

/// Of each level: the lowest bit of the GPU's address that it looks at, how
/// many entries a table has, and their bytes.
const LEVELS: [(u32, u64, u64); 5] = [
    (47, 4, 8),
    (38, 512, 8),
    (29, 512, 8),
    (21, 256, 16),
    (12, 512, 8),
];

/// Pages of tables that can be looked at: 2 MiB, for about 1 GiB of memory.
const MOST_PAGES: usize = 512;

struct Walk<'a, F> {
    tables: View<'a>,
    /// Address of the first byte of the tables, which is the root.
    start: u64,
    /// One bit for each page of them: something leads to it.
    seen: [u64; MOST_PAGES / 64],
    page: F,
}

/// Follow every entry, and judge every byte of the tables' memory. `page` gets
/// each page that the GPU can reach, and may refuse it.
fn walk(
    tables: View<'_>,
    start: u64,
    page: impl FnMut(Run) -> Result<(), &'static str>,
) -> Result<(), Wrong> {
    let pages = tables.length() / 4096;
    let mut walk = Walk {
        tables,
        start,
        seen: [0; MOST_PAGES / 64],
        page,
    };
    if pages > MOST_PAGES {
        return Err(walk.wrong("more tables than can be looked at", 0, 0, None));
    }
    walk.table(0, start, start, 0)?;
    for unused in (0..pages).filter(|page| walk.seen[page / 64] >> (page % 64) & 1 == 0) {
        walk.must_be_zero(unused as u64 * 4096, 4096, 0)?;
    }
    Ok(())
}

impl<F: FnMut(Run) -> Result<(), &'static str>> Walk<'_, F> {
    /// `at` is a byte of the tables.
    const fn wrong(&self, what: &'static str, at: u64, place: u64, memory: Option<u64>) -> Wrong {
        Wrong {
            what,
            at: self.start + at,
            place,
            memory,
        }
    }

    fn must_be_zero(&self, at: u64, length: u64, place: u64) -> Result<(), Wrong> {
        let range = at as usize..(at + length) as usize;
        match self.tables.not_zero(range) {
            None => Ok(()),
            Some(at) => {
                let what = "it has no use and is not zero";
                Err(self.wrong(what, at as u64, place, None))
            }
        }
    }

    /// The table at `address`, which the entry at `from` leads to, for the
    /// GPU's addresses from `place` on. Calls itself for the next level, so at
    /// most five deep.
    fn table(&mut self, level: usize, address: u64, from: u64, place: u64) -> Result<(), Wrong> {
        let refused = |what| Wrong {
            what,
            at: from,
            place,
            memory: Some(address),
        };
        // Addresses in entries are those of whole pages.
        let table = address
            .checked_sub(self.start)
            .filter(|table| *table < self.tables.length() as u64)
            .ok_or(refused("it leads to a table outside the tables' memory"))?;
        let number = (table / 4096) as usize;
        if self.seen[number / 64] >> (number % 64) & 1 == 1 {
            // Also what keeps a circle from taking for ever.
            return Err(refused("it leads to a table that is in use already"));
        }
        self.seen[number / 64] |= 1 << (number % 64);

        let (shift, entries, bytes) = LEVELS[level];
        let mut empty = true;
        for number in 0..entries {
            let place = place | number << shift;
            let mut at = table + number * bytes;
            if bytes == 16 {
                // The first half would lead to larger pages.
                self.must_be_zero(at, 8, place)?;
                at += 8;
            }
            let Some(entry) = self.tables.long(at as usize) else {
                return Err(self.wrong("the tables' memory ends", at, place, None));
            };
            if entry != 0 {
                empty = false;
                self.entry(level, entry, at, place)?;
            }
        }
        // Harmless, but nobody would write it. Only the root may be empty.
        if empty && level > 0 {
            return Err(refused("it leads to an empty table"));
        }
        let used = entries * bytes;
        self.must_be_zero(table + used, 4096 - used, place)
    }

    fn entry(&mut self, level: usize, entry: u64, at: u64, place: u64) -> Result<(), Wrong> {
        let bit = |number: u32| entry >> number & 1 == 1;
        // Bits 8 to 32 are bits 12 to 36 of the address.
        let memory = (entry >> 8) % (1 << 25) * 4096;
        let wrong = |walk: &Self, what| Err(walk.wrong(what, at, place, Some(memory)));
        // Bit 37 of an address has another meaning for this GPU. Above it come
        // compression and the kind of memory, and we use none.
        if entry >> 33 != 0 {
            return wrong(self, "an address too high, or a kind of memory");
        }
        let is_page = level == LEVELS.len() - 1;
        match (is_page, bit(0)) {
            (true, false) => return wrong(self, "a page that is not valid and not empty"),
            (false, true) => return wrong(self, "a large page"),
            _ => {}
        }
        // Both bits: system memory, and not through the CPU's caches.
        if !(bit(1) && bit(2)) {
            return wrong(self, "not in system memory, or through the CPU's caches");
        }
        if bit(4) || bit(7) {
            return wrong(self, "a bit that nobody uses");
        }
        if !is_page {
            if !bit(3) || bit(5) || bit(6) {
                return wrong(self, "not what leads to a table");
            }
            return self.table(level + 1, memory, self.start + at, place);
        }
        let run = Run {
            place,
            memory,
            length: 4096,
            rights: Rights {
                write: !bit(6),
                privileged: bit(5),
                cached: !bit(3),
            },
        };
        (self.page)(run).map_err(|what| self.wrong(what, at, place, Some(memory)))
    }
}
