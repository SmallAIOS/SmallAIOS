// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Tests of the lists for the first context. Every entry here is invented,
//! apart from the twelve registers that hold a buffer's address or size.

extern crate std;

use std::vec::Vec;

use super::context_lists::{ContextLists, Refused};
use super::netlist::tests::{good, write};

/// The registers that may be set to 0 only, from section 10 of the plan.
const ZEROS: [u32; 12] = [
    0x408004, 0x40800c, 0x408070, 0x4181dc, 0x418810, 0x418e24, 0x419004, 0x419034, 0x419848,
    0x419c2c, 0x419e00, 0x419e04,
];
const GO_IDLE: u32 = 0xe100;

fn read(file: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(file[at..at + 4].try_into().unwrap())
}

/// Where the row of a region is in the file's table.
fn row(file: &[u8], region: u32) -> usize {
    let mut rows = (0..49).map(|row| 8 + 12 * row);
    rows.find(|at| read(file, *at) == region).unwrap()
}

/// Where a word of an entry is.
fn at(file: &[u8], region: u32, entry: usize, word: usize) -> usize {
    let words = if [5, 34].contains(&region) { 3 } else { 2 };
    read(file, row(file, region) + 8) as usize + 4 * (entry * words + word)
}

fn put(file: &mut [u8], region: u32, entry: usize, words: &[u32]) {
    for (i, word) in words.iter().enumerate() {
        let place = at(file, region, entry, i);
        write(file, place, *word);
    }
}

/// Entries 40, 80, ... 480 of the registers are the twelve.
fn zero(which: usize) -> usize {
    40 * (which + 1)
}

pub(super) fn invented() -> Vec<u8> {
    let mut file = good();
    for entry in 0..561 {
        // 0x404800 to 0x4050c0: nothing in there is refused.
        let own = [0x404800 + 4 * entry as u32, 0, 0xa000_0000 | entry as u32];
        put(&mut file, 5, entry, &own);
    }
    for (which, address) in ZEROS.into_iter().enumerate() {
        put(&mut file, 5, zero(which), &[address, 0, 0]);
    }
    for entry in 0..935 {
        put(&mut file, 4, entry, &[entry as u32, 7 * entry as u32]);
    }
    for entry in 0..22 {
        put(&mut file, 28, entry, &[0x200 + entry as u32, 1]);
    }
    for entry in 0..67 {
        put(&mut file, 34, entry, &[0x300 + entry as u32, 2, 3]);
    }
    for entry in 0..1701 {
        let class = [0xc797, 0x902d, 0xc7c0][entry % 3];
        put(&mut file, 7, entry, &[(entry as u32) << 16 | class, 5]);
    }
    // In the middle, and where it must be. The upper bits do not matter.
    put(&mut file, 4, 500, &[GO_IDLE, 0]);
    put(&mut file, 4, 934, &[0x0100_0000 | GO_IDLE, 0]);
    put(&mut file, 28, 21, &[GO_IDLE, 0]);
    put(&mut file, 34, 66, &[GO_IDLE, 0, 0]);
    file
}

/// The answer for a file with these entries changed.
fn with(changes: &[(u32, usize, &[u32])]) -> Result<usize, Refused> {
    let mut file = invented();
    for (region, entry, words) in changes {
        put(&mut file, *region, *entry, words);
    }
    ContextLists::parse(&file).map(|lists| lists.count())
}

#[track_caller]
fn refused(region: u32, entry: usize, words: &[u32], rule: &str) {
    match with(&[(region, entry, words)]) {
        Err(Refused::Entry(r, e, found)) if (r, e) == (region, entry) => {
            assert!(found.contains(rule), "{found}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn invented_lists_are_handed_out_as_they_are() {
    let file = invented();
    let lists = ContextLists::parse(&file).unwrap();
    assert_eq!(
        [
            lists.bundles.count(),
            lists.registers.count(),
            lists.methods.count(),
            lists.each_bundles.count(),
            lists.long_bundles.count(),
            lists.count(),
        ],
        [935, 561, 1701, 22, 67, 3286]
    );
    let register = lists.registers.get(3).unwrap();
    assert_eq!(
        (register.address(), register.value()),
        (0x40480c, 0xa000_0003)
    );
    let register = lists.registers.get(zero(4)).unwrap();
    assert_eq!((register.address(), register.value()), (0x418810, 0));
    let bundle = lists.bundles.get(9).unwrap();
    assert_eq!(
        (bundle.address(), bundle.value(), bundle.is_go_idle()),
        (9, 63, false)
    );
    let idle = |entry| lists.bundles.get(entry).unwrap().is_go_idle();
    let idle: Vec<_> = (0..935).filter(|entry| idle(*entry)).collect();
    assert_eq!(idle, [500, 934]);
    let bundle = lists.each_bundles.get(20).unwrap();
    assert_eq!(
        (bundle.address(), bundle.value(), bundle.is_go_idle()),
        (0x214, 1, false)
    );
    assert!(lists.each_bundles.get(21).unwrap().is_go_idle());
    let bundle = lists.long_bundles.get(65).unwrap();
    assert_eq!(
        (bundle.address(), bundle.halves(), bundle.is_go_idle()),
        (0x341, [2, 3], false)
    );
    assert!(lists.long_bundles.get(66).unwrap().is_go_idle());
    let method = lists.methods.get(1700).unwrap();
    assert_eq!((method.address(), method.value()), (0x06a4_c7c0, 5));
    // Nothing behind the end.
    for entry in [1701, usize::MAX / 8, usize::MAX] {
        assert!(lists.methods.get(entry).is_none());
        assert!(lists.long_bundles.get(entry).is_none());
    }
    assert!(lists.registers.get(561).is_none());
    assert!(lists.bundles.get(935).is_none());
    assert!(lists.each_bundles.get(22).is_none());
}

#[test]
fn a_file_that_the_steps_before_refuse_is_refused() {
    let mut file = invented();
    file.pop();
    assert!(matches!(ContextLists::parse(&file), Err(Refused::File(_))));
    // The old stand-in has noise where our lists are.
    assert!(ContextLists::parse(&good()).is_err());
}

/// One entry less, and the bytes that it leaves given to another region.
#[test]
fn another_number_of_entries_is_refused() {
    let lengths = [
        (4, 7480, 8),
        (5, 6732, 12),
        (7, 13608, 8),
        (28, 176, 8),
        (34, 804, 12),
    ];
    for (region, bytes, entry) in lengths {
        for wrong in [0, bytes - entry, bytes - 4, bytes + 4, bytes + entry] {
            let mut file = invented();
            let row = row(&file, region);
            assert_eq!(read(&file, row + 4), bytes);
            write(&mut file, row + 4, wrong);
            assert!(ContextLists::parse(&file).is_err(), "{region}: {wrong}");
        }
    }
}

#[test]
fn a_buffer_may_only_be_set_to_0() {
    for (which, address) in ZEROS.into_iter().enumerate() {
        for value in [1, 0x8000_0000, u32::MAX] {
            refused(5, zero(which), &[address, 0, value], "that is not 0");
        }
        // Missing: the count is wrong, whatever is there instead.
        let instead: &[u32] = &[0x406000, 0, 0];
        assert_eq!(with(&[(5, zero(which), instead)]), Err(Refused::Zeros(11)));
        // There twice.
        refused(5, zero(which) + 1, &[address, 0, 0], "there before");
    }
}

#[test]
fn registers_of_others_are_refused_even_with_0() {
    let others = [
        0x4181d8, 0x418880, 0x4188a0, 0x4188bc, 0x409000, 0x409ffc, 0x41a000, 0x41affc, 0x404488,
        0x40448c, 0x4182c0, 0x41833c,
    ];
    for address in others {
        for value in [0, 1] {
            refused(5, 7, &[address, 0, value], "may not write");
        }
    }
    // In place of the twelfth as well.
    refused(5, zero(3), &[0x4181d8, 0, 0], "may not write");
    // Beside the memory unit's block and in the same 256 bytes: permitted.
    for address in [0x418800, 0x41887c, 0x4188c0, 0x4188fc] {
        assert_eq!(with(&[(5, 7, &[address, 0, 1])]), Ok(3286), "{address:#x}");
    }
    for address in [
        0, 0x403ffc, 0x400200, 0x41c000, 0x504800, 0x404801, 0x80404800,
    ] {
        refused(5, 7, &[address, 0, 0], "not a register of the graphics");
    }
    // The ends of the range belong to it.
    assert_eq!(with(&[(5, 7, &[0x404000, 0, 1])]), Ok(3286));
    assert_eq!(with(&[(5, 7, &[0x41bffc, 0, 1])]), Ok(3286));
    refused(5, 7, &[0x406000, 1, 0], "an index");
    refused(5, 560, &[0x404800, 0, 0], "there before");
}

#[test]
fn bundles_must_end_with_a_wait() {
    refused(4, 934, &[0xe104, 0], "does not wait");
    refused(28, 21, &[0xe104, 0], "does not wait");
    refused(34, 66, &[0xe104, 0, 0], "does not wait");
    // Each bit of the subcontext.
    for bit in 20..26 {
        refused(28, 5, &[1 << bit | 0x200, 0], "subcontext");
    }
    // Not looked at in the list that is for no subcontext.
    assert_eq!(with(&[(4, 5, &[1 << 20 | 0x200, 0])]), Ok(3286));
    assert_eq!(with(&[(28, 5, &[1 << 26 | 0x200, 0])]), Ok(3286));
    assert_eq!(with(&[(28, 5, &[1 << 19 | 0x200, 0])]), Ok(3286));
}

#[test]
fn only_methods_of_three_classes() {
    refused(7, 0, &[0x8000_c797, 0], "starts the write");
    refused(7, 1700, &[0x8000_902d, 0], "starts the write");
    for class in [0, 0xc7b5, 0xc6c0, 0xc796, 0xc56f] {
        refused(7, 1000, &[0x0010_0000 | class, 0], "do not know");
    }
}

/// Memory can change after the check. A list looks at each entry again.
#[test]
fn an_entry_that_breaks_a_rule_is_not_handed_out() {
    use super::context_lists::{EachBundles, Kind, Methods, Registers};
    assert!(Registers::read([0x418810, 0, 0]).is_ok());
    assert!(Registers::read([0x418810, 0, 1]).is_err());
    assert!(Registers::read([0x418880, 0, 0]).is_err());
    assert!(EachBundles::read([1 << 20, 0, 0]).is_err());
    assert!(Methods::read([0x8000_c797, 0, 0]).is_err());
}

/// Refusals go to the serial port, beside the owner's file: numbers of regions
/// and entries, never an address or a value.
#[test]
fn a_refusal_names_no_content() {
    use std::string::ToString;
    let found = with(&[(5, 7, &[0x418880, 0, 0x1234_5678])]).unwrap_err();
    assert_eq!(
        found.to_string(),
        "region 5, entry 7: a register that this list may not write"
    );
    assert_eq!(
        Refused::Zeros(11).to_string(),
        "region 5: 11 entries set a buffer's register to 0, wanted 12"
    );
}

/// Before each visit, on the PC, with the same code as in the image:
///
/// `ORIN_GPU_NETLIST=<file> cargo test … -- --ignored --nocapture the_real_lists`.
///
/// It prints counts, or the first refusal's entry and rule.
#[test]
#[ignore = "needs NVIDIA's file, named by ORIN_GPU_NETLIST"]
fn the_real_lists_are_accepted_for_step_7() {
    let path = std::env::var_os("ORIN_GPU_NETLIST").expect("ORIN_GPU_NETLIST names the file");
    let file = std::fs::read(path).unwrap();
    match ContextLists::parse(&file) {
        Ok(lists) => {
            let denied = |entry: &usize| {
                let register = lists.registers.get(*entry).unwrap();
                ZEROS.contains(&register.address())
            };
            let zeros = (0..lists.registers.count()).filter(denied).count();
            std::println!(
                "accepted: bundles {}, registers {} ({zeros} set a buffer to 0), methods {}, \
                 bundles for each subcontext {}, long bundles {}",
                lists.bundles.count(),
                lists.registers.count(),
                lists.methods.count(),
                lists.each_bundles.count(),
                lists.long_bundles.count()
            );
            assert_eq!(zeros, 12);
        }
        Err(refused) => panic!("{refused}"),
    }
}
