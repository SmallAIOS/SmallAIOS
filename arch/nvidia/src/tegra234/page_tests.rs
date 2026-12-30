// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The builder of the GPU's page tables against the walker, and both against
//! entries worked out by hand.

extern crate std;

use alloc::{collections::BTreeMap, format, string::ToString, vec::Vec};

use super::page_tables::{directory_entry, page_entry, Rights, Tables, MOST};
use super::page_walk::{compare, Checked, Run, Wrong};
use super::region::{tests::lend, tests::unmap, tests::window, Piece, Region, PAGE, WINDOW};

const READ: Rights = Rights::READ;
const WRITE: Rights = Rights::READ_WRITE;
/// What each level's entries span, from the root on.
const SPANS: [u64; 5] = [1 << 47, 1 << 38, 1 << 29, 1 << 21, 1 << 12];

struct Dice(u64);

impl Dice {
    fn below(&mut self, end: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) % end
    }
}

fn pages(region: &mut Region, count: u64) -> Piece {
    region.take(count * PAGE, PAGE).unwrap()
}

fn verdict(tables: &Tables) -> Result<(), Wrong> {
    let memory = tables.memory();
    compare(memory.view(), memory.address(), tables.mappings())
}

/// Memory of a region, whatever Rust thinks of who owns it: the tests damage
/// tables that are finished.
fn peek(address: u64) -> u64 {
    // SAFETY: the callers pass addresses in a region that they hold.
    unsafe { (address as *const u64).read_volatile() }
}

fn poke(address: u64, value: u64) {
    // SAFETY: as above.
    unsafe { (address as *mut u64).write_volatile(value) }
}

/// Every entry of the tables that is not zero: its byte, and what it holds.
fn entries(tables: &Tables) -> Vec<(u64, u64)> {
    let memory = tables.memory();
    (0..memory.length())
        .step_by(8)
        .map(|at| (at, peek(memory.address() + at)))
        .filter(|(_, entry)| *entry != 0)
        .collect()
}

/// Read by hand from NVIDIA's header: address >> 12 from bit 8 on, and in the
/// low byte 1 valid, 6 system memory, 8 uncached, 0x20 privileged, 0x40 read
/// only.
#[test]
fn entries_are_as_worked_out_by_hand() {
    assert_eq!(directory_entry(0x2_7be0_1000), 0x27be_010e);
    assert_eq!(directory_entry(0x1f_ffff_f000), 0x1_ffff_ff0e);
    let all = |write, privileged, cached| Rights {
        write,
        privileged,
        cached,
    };
    for (rights, low) in [
        (READ, 0x4f),
        (WRITE, 0x0f),
        (all(false, false, true), 0x47),
        (all(true, false, true), 0x07),
        (all(false, true, false), 0x6f),
        (all(true, true, false), 0x2f),
        (all(false, true, true), 0x67),
        (all(true, true, true), 0x27),
    ] {
        assert_eq!(page_entry(0x2_7be0_1000, rights), 0x27be_0100 | low);
        assert_eq!(page_entry(0x1f_ffff_f000, rights), 0x1_ffff_ff00 | low);
    }
}

/// One page, at an address with another number at each level.
#[test]
fn entries_are_where_the_address_says() {
    lend(|mut region| {
        let mut tables = Tables::new(pages(&mut region, 6));
        let page = pages(&mut region, 1);
        let place = 2 << 47 | 3 << 38 | 5 << 29 | 7 << 21 | 9 << 12;
        tables.map(&page, place, READ).unwrap();
        let root = tables.memory().address();
        let table = |number: u64| directory_entry(root + number * 4096);
        assert_eq!(
            entries(&tables),
            [
                (2 * 8, table(1)),
                (4096 + 3 * 8, table(2)),
                (2 * 4096 + 5 * 8, table(3)),
                // 16 bytes each, and small pages in the second half.
                (3 * 4096 + 7 * 16 + 8, table(4)),
                (4 * 4096 + 9 * 8, page_entry(page.address(), READ)),
            ]
        );
        assert_eq!(verdict(&tables), Ok(()));
    });
}

/// The memory behind each page of the GPU's.
type Model = BTreeMap<u64, (u64, Rights)>;

fn listed(checked: &Checked) -> (Model, usize) {
    let mut model = Model::new();
    let (mut runs, mut last) = (0, None::<Run>);
    let each = |run: Run| {
        for offset in (0..run.length).step_by(4096) {
            let page = (run.memory + offset, run.rights);
            assert_eq!(model.insert(run.place + offset, page), None);
        }
        if let Some(last) = last {
            assert!(last.place + last.length <= run.place);
        }
        last = Some(run);
        runs += 1;
    };
    checked.list(each).unwrap();
    (model, runs)
}

/// An address that is often at or near a border of some level, or of all.
fn some_place(dice: &mut Dice) -> u64 {
    let span = SPANS[dice.below(5) as usize];
    let border = dice.below((1 << 49) / span) * span;
    let place = match dice.below(4) {
        0 => border,
        1 => border.wrapping_sub(dice.below(40) * PAGE),
        2 => border + dice.below(600) * PAGE,
        // Close to the others, so that some meet.
        _ => 1 << 30 | dice.below(4000) * PAGE,
    };
    place % (1 << 49)
}

#[test]
fn builder_and_walker_agree_on_random_layouts() {
    let mut dice = Dice(0x5a11_a105_0bad_cafe);
    let (mut mapped, mut refused, mut most) = (0, 0, 0);
    for _ in 0..12 {
        lend(|mut region| {
            for _ in 0..8 {
                let mut tables = Tables::new(pages(&mut region, 160));
                let mut model = Model::new();
                for _ in 0..=dice.below(16) {
                    let length = match dice.below(4) {
                        0 => 1,
                        1 => 1 + dice.below(4),
                        2 => 1 + dice.below(40),
                        _ => 500 + dice.below(30),
                    };
                    let align = PAGE << dice.below(5);
                    let Some(piece) = region.take(length * PAGE, align) else {
                        break;
                    };
                    let rights = Rights {
                        write: dice.below(2) == 0,
                        privileged: dice.below(3) == 0,
                        cached: dice.below(3) == 0,
                    };
                    let place = some_place(&mut dice);
                    let wanted: Vec<_> = (0..length)
                        .map(|page| page * PAGE)
                        .map(|at| (place + at, (piece.address() + at, rights)))
                        .collect();
                    let fits = wanted.iter().all(|(place, _)| {
                        (65536..1 << 49).contains(place) && !model.contains_key(place)
                    });
                    let done = tables.map(&piece, place, rights);
                    assert_eq!(done.is_ok(), fits, "{place:#x} {length}: {done:?}");
                    if fits {
                        model.extend(wanted);
                        mapped += 1;
                    } else {
                        refused += 1;
                    }
                }
                most = most.max(tables.mappings().len());
                let checked = Checked::new(tables, |_| {}).unwrap();
                let (found, _) = listed(&checked);
                assert!(found == model);
            }
        });
    }
    assert!(mapped > 300 && refused > 20 && most > 10);
}

/// Three pieces in three tables, with a gap and a border of 2 MiB, and one
/// page of the tables' memory left over.
fn small(region: &mut Region) -> Tables {
    let mut tables = Tables::new(pages(region, 7));
    let [a, b, c] = [3, 2, 1].map(|count| pages(region, count));
    let border = 5 << 21;
    tables.map(&a, border - 2 * PAGE, READ).unwrap();
    tables.map(&b, border + 4 * PAGE, WRITE).unwrap();
    let rights = Rights {
        write: false,
        privileged: true,
        cached: true,
    };
    tables.map(&c, border + 511 * PAGE, rights).unwrap();
    assert_eq!(entries(&tables).len(), 3 + 2 + 6);
    tables
}

/// All of them, also in memory that the GPU would never look at. So there is
/// no bit that would have to be shown harmless.
#[test]
fn every_single_changed_bit_is_found() {
    const HELPERS: u64 = 8;
    let found: Vec<BTreeMap<&str, u32>> = std::thread::scope(|scope| {
        let helpers: Vec<_> = (0..HELPERS)
            .map(|helper| {
                scope.spawn(move || {
                    lend(|mut region| {
                        let tables = small(&mut region);
                        let (start, length) = (tables.memory().address(), tables.memory().length());
                        let mut found = BTreeMap::new();
                        for at in (8 * helper..length).step_by(8 * HELPERS as usize) {
                            let good = peek(start + at);
                            for bit in 0..64 {
                                poke(start + at, good ^ 1 << bit);
                                let wrong = verdict(&tables).expect_err("a changed bit");
                                *found.entry(wrong.what).or_insert(0) += 1;
                            }
                            poke(start + at, good);
                        }
                        assert_eq!(verdict(&tables), Ok(()));
                        found
                    })
                })
            })
            .collect();
        helpers.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut all = BTreeMap::new();
    for (what, count) in found.into_iter().flatten() {
        *all.entry(what).or_insert(0) += count;
    }
    assert_eq!(all.values().sum::<u32>(), 7 * 4096 * 8);
    // Of the 11 entries: bit 0 of the 5 that lead to tables; the read-only,
    // privileged and uncached bits of the 6 pages.
    assert!(all["a large page"] >= 5);
    assert_eq!(all["it gives other rights than were asked for"], 6 * 3);
    // Two tables of pages have 1018 empty entries. In each, the bits 1 to 32;
    // and the valid bits of the 6 pages.
    let not_valid = all["a page that is not valid and not empty"];
    assert_eq!(not_valid, (2 * 512 - 6) * 32 + 6);
}

/// What a changed bit means, at the bits that matter most.
#[test]
fn the_reason_names_the_place_and_the_memory() {
    lend(|mut region| {
        let tables = small(&mut region);
        let start = tables.memory().address();
        let read_only = tables.mappings()[0];
        let of = |entry: u64| {
            let mut all = entries(&tables).into_iter();
            start + all.find(|(_, value)| *value == entry).unwrap().0
        };
        let page = of(page_entry(read_only.address(), READ));
        let last = |entry: u64, bit: u32| {
            let good = peek(entry);
            poke(entry, good ^ 1 << bit);
            let wrong = verdict(&tables).unwrap_err();
            poke(entry, good);
            assert_eq!(wrong.at, entry);
            wrong
        };
        // The read-only bit gone.
        let wrong = last(page, 6);
        assert_eq!(wrong.what, "it gives other rights than were asked for");
        assert_eq!(wrong.place, read_only.place());
        assert_eq!(wrong.memory, Some(read_only.address()));
        assert_eq!(
            wrong.to_string(),
            format!(
                "{}: table entry at {page:#x}, GPU address {:#x}, memory {:#x}",
                wrong.what,
                read_only.place(),
                read_only.address()
            )
        );
        // Another page, a page above what an address can be, and a kind.
        let wrong = last(page, 20);
        assert_eq!(wrong.what, "it leads to other memory than was asked for");
        assert_eq!(wrong.memory, Some(read_only.address() ^ 1 << 24));
        for bit in [33, 36, 55, 56, 63] {
            let what = "an address too high, or a kind of memory";
            assert_eq!(last(page, bit).what, what);
        }
        // The root's entry as a large page, and to a table elsewhere.
        assert_eq!(last(start, 0).what, "a large page");
        let wrong = last(start, 26);
        assert_eq!(wrong.what, "it leads to a table outside the tables' memory");
        assert_eq!(wrong.memory, Some((start + PAGE) ^ 1 << 30));
    });
}

/// The rest of the region, its guards, the tables themselves, the kernel, the
/// protected memory: an entry to any of them is found and named.
#[test]
fn memory_that_was_not_asked_for_is_refused() {
    lend(|mut region| {
        let tables = small(&mut region);
        let start = tables.memory().address();
        let never_mapped = pages(&mut region, 1);
        let last = tables.mappings()[1];
        let entry_of = |address: u64| {
            let wanted = page_entry(address, WRITE);
            start + entries(&tables).iter().find(|e| e.1 == wanted).unwrap().0
        };
        let end = entry_of(last.address() + last.length() - PAGE);
        for memory in [
            // One page more than was asked for.
            last.address() + last.length(),
            never_mapped.address(),
            region.span().0,
            region.base() - PAGE,
            region.span().1 - PAGE,
            start,
            start + PAGE,
            0x8020_0000,
            0x4_7d00_0000,
            // Asked for, but elsewhere.
            tables.mappings()[0].address(),
            0,
        ] {
            // Behind the last entry of a piece, then in its place.
            for (entry, what) in [
                (end + 8, "nothing was asked for there"),
                (end, "it leads to other memory than was asked for"),
            ] {
                let good = peek(entry);
                poke(entry, page_entry(memory, WRITE));
                let wrong = verdict(&tables).unwrap_err();
                assert_eq!((wrong.what, wrong.at), (what, entry));
                assert_eq!(wrong.memory, Some(memory));
                poke(entry, good);
            }
        }
        // One page fewer.
        let good = peek(end);
        poke(end, 0);
        let wrong = verdict(&tables).unwrap_err();
        assert_eq!(wrong.what, "part of what was asked for is missing");
        assert_eq!(wrong.memory, Some(last.address()));
        poke(end, good);
        assert_eq!(verdict(&tables), Ok(()));
    });
}

/// Tables that lead to themselves, to one another twice, or out of their
/// memory. The walk must end, and read nothing elsewhere.
#[test]
fn circles_and_shared_tables_are_refused() {
    lend(|mut region| {
        let tables = small(&mut region);
        let (start, length) = (tables.memory().address(), tables.memory().length());
        let used = "it leads to a table that is in use already";
        let outside = "it leads to a table outside the tables' memory";
        let links: Vec<_> = entries(&tables).into_iter().take(5).collect();
        for (at, good) in links {
            for table in 0..7 {
                let link = directory_entry(start + table * PAGE);
                if link == good {
                    continue;
                }
                poke(start + at, link);
                assert!(verdict(&tables).is_err());
            }
            poke(start + at, directory_entry(start));
            assert_eq!(verdict(&tables).unwrap_err().what, used);
            for table in [0, 4096, start - PAGE, start + length, (1 << 37) - PAGE] {
                poke(start + at, directory_entry(table));
                let wrong = verdict(&tables).unwrap_err();
                assert_eq!((wrong.what, wrong.memory), (outside, Some(table)));
            }
            poke(start + at, good);
        }
        // All entries of a full table to the same next one: without the count
        // of tables this would take 512 times 512 times 256 walks.
        for table in [1, 2, 3, 4, 5, 6] {
            for at in (0..PAGE).step_by(8) {
                let next = start + (table % 6 + 1) * PAGE;
                poke(start + table * PAGE + at, directory_entry(next));
            }
        }
        assert!(verdict(&tables).is_err());
    });
}

/// Several changed bytes, or nothing but noise.
#[test]
fn no_random_change_gets_through() {
    let mut dice = Dice(0x0123_4567_89ab_cdef);
    lend(|mut region| {
        let tables = small(&mut region);
        let (start, length) = (tables.memory().address(), tables.memory().length());
        let good: Vec<u64> = (0..length / 8).map(|i| peek(start + 8 * i)).collect();
        let used: Vec<u64> = entries(&tables).iter().map(|entry| entry.0 / 8).collect();
        for round in 0..4000 {
            let mut changed = Vec::new();
            for _ in 0..=dice.below(5) {
                let at = match round % 2 {
                    0 => used[dice.below(used.len() as u64) as usize],
                    _ => dice.below(length / 8),
                };
                // Often an entry that looks right.
                let value = match dice.below(3) {
                    0 => dice.below(u64::MAX),
                    1 => directory_entry(start + dice.below(8) * PAGE),
                    _ => page_entry(region.base() + dice.below(20) * PAGE, WRITE),
                };
                poke(start + 8 * at, value);
                changed.push(at);
            }
            let same = changed
                .iter()
                .all(|at| peek(start + 8 * at) == good[*at as usize]);
            assert_eq!(verdict(&tables).is_ok(), same, "{changed:?}");
            for at in changed {
                poke(start + 8 * at, good[at as usize]);
            }
        }
        for _ in 0..200 {
            for at in 0..length / 8 {
                poke(start + 8 * at, dice.below(u64::MAX));
            }
            assert!(verdict(&tables).is_err());
        }
    });
}

#[test]
fn the_builder_refuses_what_it_cannot_do() {
    lend(|mut region| {
        let mut tables = Tables::new(pages(&mut region, 20));
        let [a, b] = [2, 2].map(|count| pages(&mut region, count));
        let before = |tables: &Tables| (entries(tables), tables.mappings().to_vec());
        tables.map(&a, 0x10_0000, READ).unwrap();
        let good = before(&tables);
        let top = 1 << 49;
        for (piece, place, what) in [
            (&b, 0x20_0800, "the GPU's address is not that of a page"),
            (&b, 0, "the GPU's lowest addresses stay empty"),
            (&b, 0xf000, "the GPU's lowest addresses stay empty"),
            (&b, top - PAGE, "the GPU has no such address"),
            (&b, top, "the GPU has no such address"),
            (&b, u64::MAX - 0xfff, "the GPU has no such address"),
            (&b, 0xf_f000, "something else is at the GPU's address"),
            (&b, 0x10_1000, "something else is at the GPU's address"),
            // Else it could be written through the second address.
            (&a, 0x20_0000, "the memory is in these tables already"),
        ] {
            assert_eq!(tables.map(piece, place, WRITE), Err(what), "{place:#x}");
            assert_eq!(before(&tables), good);
        }
        // Right beside the first, at the lowest and at the last address.
        tables.map(&b, 0x10_2000, WRITE).unwrap();
        for place in [0x1_0000, top - PAGE] {
            tables.map(&pages(&mut region, 1), place, WRITE).unwrap();
        }
        while tables.mappings().len() < MOST {
            let place = 0x18_0000 + tables.mappings().len() as u64 * PAGE;
            tables.map(&pages(&mut region, 1), place, READ).unwrap();
        }
        let more = tables.map(&pages(&mut region, 1), 0x1f_0000, READ);
        assert_eq!(more, Err("too many pieces for one set of tables"));
        assert_eq!(verdict(&tables), Ok(()));
    });
}

/// The builder says so, and the check does not take what is there by then.
#[test]
fn tables_that_ran_out_of_memory_are_refused() {
    lend(|mut region| {
        let mut tables = Tables::new(pages(&mut region, 5));
        let piece = pages(&mut region, 4);
        let place = (1 << 21) - 2 * PAGE;
        let full = Err("no memory left for the tables");
        assert_eq!(tables.map(&piece, place, WRITE), full);
        assert!(tables.mappings().is_empty());
        let wrong = Checked::new(tables, |_| {}).unwrap_err();
        assert_eq!(wrong.what, "nothing was asked for there");
        assert_eq!((wrong.place, wrong.memory), (place, Some(piece.address())));
    });
}

/// Also when not one page was written: the entries on the way to it were.
#[test]
fn a_way_to_nowhere_is_refused() {
    lend(|mut region| {
        for memory in 2..5 {
            let mut tables = Tables::new(pages(&mut region, memory));
            let done = tables.map(&pages(&mut region, 1), 1 << 30, WRITE);
            assert_eq!(done, Err("no memory left for the tables"));
            let wrong = verdict(&tables).unwrap_err();
            assert_eq!(wrong.what, "it leads to an empty table");
        }
        // The spare table, from an entry that nobody asked for.
        let tables = small(&mut region);
        let start = tables.memory().address();
        poke(start + 8, directory_entry(start + 6 * PAGE));
        let wrong = verdict(&tables).unwrap_err();
        assert_eq!(wrong.what, "it leads to an empty table");
        assert_eq!((wrong.at, wrong.place), (start + 8, 1 << 47));
    });
}

#[test]
fn old_content_of_the_memory_does_not_matter() {
    lend(|mut region| {
        let memory = pages(&mut region, 6);
        for at in (0..memory.length()).step_by(8) {
            poke(memory.address() + at, u64::MAX);
        }
        let mut tables = Tables::new(memory);
        tables.map(&pages(&mut region, 1), 1 << 30, READ).unwrap();
        assert_eq!(verdict(&tables), Ok(()));
    });
}

/// The CPU's caches are cleaned before the first look, and for all of the
/// tables: what comes to light only then is seen.
#[test]
fn the_check_looks_after_the_cleaning() {
    lend(|mut region| {
        let tables = small(&mut region);
        let (start, length) = (tables.memory().address(), tables.memory().length());
        let wrong = Checked::new(tables, |memory| {
            assert_eq!((memory.start(), memory.length()), (start, length));
            poke(start + length - 8, 1);
        });
        assert_eq!(wrong.unwrap_err().at, start + length - 8);
    });
}

#[test]
fn the_list_is_short_and_says_it_all() {
    lend(|mut region| {
        let mut tables = Tables::new(pages(&mut region, 8));
        let [a, b, c, d] = [2, 3, 1, 1].map(|count| pages(&mut region, count));
        let place = 1 << 30;
        // Side by side for both, so one row; then other rights; then a gap.
        tables.map(&b, place + 2 * PAGE, WRITE).unwrap();
        tables.map(&a, place, WRITE).unwrap();
        tables.map(&c, place + 5 * PAGE, READ).unwrap();
        tables.map(&d, place + 7 * PAGE, READ).unwrap();
        let checked = Checked::new(tables, |_| {}).unwrap();
        let mut lines = Vec::new();
        checked.list(|run| lines.push(run.to_string())).unwrap();
        let at = a.address();
        let line = |place: u64, from: u64, to: u64, rights: &str| {
            let (from, to) = (at + from * PAGE, at + to * PAGE);
            format!("GPU address {place:#x}: memory {from:#x} to {to:#x}, {rights}")
        };
        assert_eq!(
            lines,
            [
                line(0x4000_0000, 0, 5, "read and write"),
                line(0x4000_5000, 5, 6, "read only"),
                line(0x4000_7000, 6, 7, "read only"),
            ]
        );
        assert_eq!(listed(&checked).1, 3);
        // No tables but empty ones lead nowhere.
        let empty = Checked::new(Tables::new(pages(&mut region, 1)), |_| {}).unwrap();
        empty.list(|run| panic!("{run}")).unwrap();
    });
}

/// More than the walker keeps count of.
#[test]
fn too_many_tables_are_refused() {
    lend(|mut region| {
        let tables = Tables::new(pages(&mut region, 512));
        assert_eq!(verdict(&tables), Ok(()));
        let tables = Tables::new(pages(&mut region, 513));
        let wrong = verdict(&tables).unwrap_err();
        assert_eq!(wrong.what, "more tables than can be looked at");
    });
}

/// All 675 MiB: as many tables as the plan has counted, each byte where it
/// belongs, and somebody can look after other things after each 2 MiB.
#[test]
fn the_whole_window_has_its_tables() {
    use std::time::Instant;
    const START: u64 = 0x4000_0000;
    lend(|mut region| {
        let mut window = window(WINDOW);
        let (start, end) = window.span();
        let weights = window.take_weights().unwrap();
        // Root and two directories above, then what the constant says.
        let count = 3 + super::regs::WINDOW_TABLE_PAGES;
        let mut tables = Tables::new(pages(&mut region, count));
        let refused = tables.map(&weights, START, WRITE);
        assert_eq!(refused, Err("the GPU may never write to this memory"));
        let mut last = Instant::now();
        let (mut calls, mut longest) = (0, 0);
        let mut between = || {
            calls += 1;
            longest = longest.max(last.elapsed().as_micros());
            last = Instant::now();
        };
        let mapped = tables.map_long(&weights, START, READ, &mut between);
        assert_eq!(mapped, Ok(()));
        let last_page = tables.memory().address() + (count - 1) * PAGE;
        assert_ne!(peek(last_page), 0, "a page too many");
        let begun = Instant::now();
        let checked = Checked::new_long(tables, |_| {}, between).unwrap();
        let took = begun.elapsed();
        assert_eq!(calls, 2 * 338);
        let mut runs = Vec::new();
        let begun = Instant::now();
        checked.list(|run| runs.push(run)).unwrap();
        std::println!(
            "check {took:?}, list {:?}, longest between {longest} us",
            begun.elapsed()
        );
        let whole = Run {
            place: START,
            memory: start + (64 << 10),
            length: 45 * 7680 * 1024 * 2,
            rights: READ,
        };
        assert_eq!(runs, [whole]);
        assert_eq!(START + whole.length, 0x6a30_0000);
        unmap(start, end - start);
        // One page less is too little.
        let mut window = super::region::tests::window(WINDOW);
        let (start, end) = window.span();
        let mut tables = Tables::new(pages(&mut region, count - 1));
        let mapped = tables.map(&window.take_weights().unwrap(), START, READ);
        assert_eq!(mapped, Err("no memory left for the tables"));
        unmap(start, end - start);
    });
}
