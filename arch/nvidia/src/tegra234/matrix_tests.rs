// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step 9: its numbers, and its launches on the simulated board. That one has
//! what our board has logged in step 8: 306 MHz for the GPCs, 204 MHz for the
//! memory, and marks that come after some 100 us.

extern crate std;

use alloc::{boxed::Box, format, string::String, vec, vec::Vec};
use std::sync::OnceLock;

use super::copy_simulator::{Copy, EVER};
use super::copy_tests::each_of;
use super::first_context_tests::our_files;
use super::image::{Image, Kind};
use super::image_tests::{code_of, fake, invented, usual, Fake};
use super::matrix::{
    check_kernel, limit, parse_matrix, Answer, Case, Numbers, MAX_MATRIX_FILE, MOST_ROWS, PRODUCTS,
    ROWS_AT_ONCE, SHAPES,
};
use super::region::tests::lend;
use super::simulator::Event::{self, Announced, Read, Said, Wrote};
use super::simulator::{Chip, Orin, SECOND};
use super::steps::{go_through, run, End};
use super::vector_simulator::{Fault, Kernels, Program, Slip};
use smallaios_kernel::work_gate::Reason;

pub(super) const UNKNOWN: End = End::SwitchOff("a GPU step failed after it had changed the GPU");
pub(super) const DOORBELL: Event = Wrote(0xbb_0090, 1);
/// Launches of step 8.
pub(super) const BEFORE: usize = 201;

pub(super) type Result9 = (Orin, Result<bool, End>);

fn product() -> Fake {
    use Kind::{Address, Number};
    let parameters = [Address, Address, Address, Number, Number];
    // The numbers of our own build.
    fake("mv_panel", 3072, 37, &parameters)
}

fn all_kernels() -> Vec<Fake> {
    let mut all = usual();
    all.push(product());
    all
}

pub(super) fn our_kernels() -> Image<'static> {
    static IMAGE: OnceLock<Image<'static>> = OnceLock::new();
    *IMAGE.get_or_init(|| invented(&all_kernels()))
}

pub(super) fn prepare(board: &mut Orin) {
    let all = all_kernels();
    let of = |name: &str| code_of(all.iter().find(|fake| fake.name == name).unwrap());
    prepare_with(board, our_kernels(), of);
}

fn prepare_with(board: &mut Orin, image: Image<'static>, of: impl Fn(&str) -> Vec<u8>) {
    board.kernels = Some(image);
    let programs = vec![
        (of("vector_add"), Program::Add),
        (of("write_last"), Program::Last),
        (of("mv_panel"), Program::Product),
    ];
    board.chip.borrow_mut().at_step_8 = Some(programs);
}

/// Steps 1 to 9 without the watch.
pub(super) fn go(change: impl FnOnce(&mut Orin)) -> Result9 {
    lend(|region| {
        let mut board = Orin::with_context(region, our_files());
        prepare(&mut board);
        change(&mut board);
        let end = go_through(&mut board, 9).map(|running| running.is_some());
        board.region = None;
        (board, end)
    })
}

/// All products in their real sizes with an image that was not invented. For
/// the test that takes one from this PC.
pub fn an_image_gets_through(image: Image<'static>) {
    let result = go(|board| {
        board.most_rows = MOST_ROWS;
        prepare_with(board, image, |name| {
            image.kernel(name).unwrap().code().to_vec()
        });
    });
    passed(&result, 41);
}

fn host(change: impl FnOnce(&mut Copy) + 'static) -> Result9 {
    go(|board| {
        let change = |chip: &mut Chip| change(chip.copy.as_mut().unwrap());
        board.chip.borrow_mut().at_step_7 = Some(Box::new(change));
    })
}

fn kernels(change: impl FnOnce(&mut Kernels) + 'static) -> Result9 {
    host(|host| change(&mut host.kernels))
}

/// One product, counted from 1, goes wrong.
fn fault(product: usize, fault: Fault) -> Result9 {
    kernels(move |kernels| kernels.faults = vec![(BEFORE + product - 1, fault)])
}

pub(super) fn text(board: &Orin) -> String {
    let all = board.text();
    let start = all.find("GPU step 9: ");
    all[start.unwrap_or_else(|| panic!("no step 9:\n{all}"))..].into()
}

#[track_caller]
pub(super) fn has(board: &Orin, wanted: &str) {
    let all = text(board);
    assert!(all.contains(wanted), "no '{wanted}' in:\n{all}");
}

pub(super) fn step_9(board: &Orin) -> Vec<Event> {
    let mut events = board.events();
    let first = |e: &Event| matches!(e, Said(line) if line.starts_with("GPU step 9: "));
    let start = events.iter().position(first).expect("no step 9");
    events.split_off(start)
}

pub(super) fn bells(board: &Orin) -> usize {
    step_9(board).iter().filter(|e| **e == DOORBELL).count()
}

/// The temperature gets its turn at least every 100 ms, from the first register
/// of step 9 on.
pub(super) fn no_long_gap(board: &Orin) {
    let is_access = |event: &&Event| matches!(event, Read(_) | Wrote(..));
    let begins = {
        let chip = board.chip.borrow();
        let after = step_9(board).iter().filter(is_access).count();
        chip.times[chip.times.len() - after]
    };
    let looks = board.boundaries.windows(2).filter(|pair| pair[1] >= begins);
    let longest = looks.map(|pair| pair[1] - pair[0]).max().unwrap();
    assert!(longest < SECOND / 10, "{longest} us:\n{}", text(board));
}

#[track_caller]
fn passed((board, end): &Result9, equal: usize) {
    assert_eq!(*end, Ok(true), "{}", text(board));
    let line = format!("THE MATRIX PRODUCT IS RIGHT: 41 of 41, bits equal in {equal} of 41. ");
    has(board, &line);
    has(board, "GPU step 9 of 9 done");
    let all = board.text();
    let of_8 = "OUR KERNELS RUN ON THE GPU: 201 of 201 launches right, all results compared. \
                Error words not seen: 0\nguard bands unchanged\nGPU step 8 of 9 done. Its channel \
                stays for step 9";
    assert!(all.contains(of_8), "{all}");
    assert!(
        !all.contains("FAILED") && !all.contains("has failed"),
        "{all}"
    );
    let chip = board.chip.borrow();
    assert_eq!(chip.flags, [0; 3]);
    let host = chip.copy.as_ref().unwrap();
    assert_eq!((host.doorbells, &host.submits[..]), (244, &[2, 0][..]));
    drop(chip);
    no_long_gap(board);
}

/// Failed for this reason and for good: a report, no launch after it, and the
/// board goes off.
#[track_caller]
pub(super) fn failed((board, end): &Result9, why: &str) {
    let all = text(board);
    has(board, &format!("Step 9 has failed {why}"));
    assert_eq!(all.matches("Step 9 has failed").count(), 1, "{all}");
    let reason = &why[why.find(": ").unwrap() + 2..];
    has(board, &format!("GPU step 9 of 9 FAILED: {reason}"));
    assert!(!all.contains("THE MATRIX PRODUCT IS RIGHT"), "{all}");
    assert_eq!(*end, Err(UNKNOWN), "{all}");
    has(board, "flags left by step 9: ring");
    let last = all.lines().last().unwrap();
    assert!(last.ends_with("STILL ON appears: CUT THE POWER AT ONCE"));
    let events = step_9(board);
    let is_failure = |e: &Event| matches!(e, Said(line) if line.starts_with("Step 9 has failed"));
    let at = events.iter().position(is_failure).unwrap();
    assert!(
        !events[at..].contains(&DOORBELL),
        "a launch after a failure"
    );
    no_long_gap(board);
}

pub(super) const FIRST: &str = "with the first matrix product: ";
pub(super) const MANY: &str = "with the matrix products: ";

/// What each launch has to be: rows, columns and vector.
fn wanted() -> Vec<(u32, u32, usize)> {
    let shapes = [
        (256, 1024),
        (1024, 1024),
        (4096, 1024),
        (1024, 2048),
        (6272, 1024),
    ];
    let numbers = [0, 1, 2, 3, 4, 0].into_iter();
    let numbers = numbers.chain((0..25).map(|i| i % 5)).chain([4; 10]);
    let of = |(i, shape): (usize, usize)| (shapes[shape].0, shapes[shape].1, i % 4);
    numbers.enumerate().map(of).collect()
}

/// The real sizes. All other runs take 512 rows at most, for the time of the
/// tests.
#[test]
fn a_good_run_makes_exactly_these_products() {
    let result = go(|board| board.most_rows = MOST_ROWS);
    passed(&result, 41);
    let board = result.0;
    let chip = board.chip.borrow();
    let launches = &chip.copy.as_ref().unwrap().kernels.launches[BEFORE..];
    assert_eq!((launches.len(), PRODUCTS), (41, 41));
    for (number, (launch, wanted)) in launches.iter().zip(wanted()).enumerate() {
        let (rows, _, vector) = wanted;
        let places = [
            0x1020_0000,
            0x100e_0000 + 0x2000 * vector as u64,
            0x1010_1000 + 0xa000 * (number as u64 % 2),
        ];
        assert_eq!(*launch, (Program::Product, places.to_vec(), rows));
    }
    for line in [
        "the first product: 1 of 1 right. ",
        "each shape once: 5 of 5 right. ",
        "each shape 5 times: 25 of 25 right. ",
        "the largest shape: 10 of 10 right. ",
        "the largest shape: bits equal to the CPU's in 10 of 10. ",
        "6272x1024: 10 times, ",
        // What 204 MHz allow, less what the looks for the mark add.
        " at most. 6.",
        // As our board said after each part of step 8.
        "clocks: GPC 0 306000000 Hz, GPUSYS 918000000 Hz, memory 204000000 Hz\n",
        "it has read 244 entries of its ring\ncode, constants",
    ] {
        has(&board, line);
    }
    assert!(!text(&board).contains("NOTE"), "{}", text(&board));
    drop(chip);
    // While the CPU works out its answers, somebody looks at the temperature
    // and the PMU after every few rows.
    let events = step_9(&board);
    let is_line = |e: &Event| matches!(e, Said(line) if line.starts_with("made-up weights"));
    let before = events.iter().position(is_line).unwrap();
    let looks = events[..before].iter().filter(|e| matches!(e, Read(_)));
    let rows: u32 = SHAPES.iter().map(|shape| shape.rows).sum();
    let (looks, wanted) = (looks.count(), rows as usize / ROWS_AT_ONCE);
    assert_eq!((rows, ROWS_AT_ONCE), (12_672, 32));
    assert!(looks >= wanted, "{looks} looks, not {wanted}");
    // Nothing else of the GPU is touched than in step 8.
    let writes: Vec<_> = step_9(&board)
        .into_iter()
        .filter(|event| matches!(event, Wrote(offset, _) if !super::copy_tests::of_pmu(*offset)))
        .collect();
    let launch = [
        DOORBELL,
        Wrote(0x7_0000, 1),
        Wrote(0x7_0010, 1),
        Wrote(0x7_0000, 1),
    ];
    assert!(writes.chunks(4).take(41).all(|chunk| chunk == launch));
    assert_eq!(writes.len(), 4 * 41 + 7);
}

/// With a limit of 8 the step before is the last one, with every event as it
/// was, whether or not the image has the new kernel.
#[test]
fn a_limit_of_8_is_as_it_was() {
    let run = |fakes: Vec<Fake>, limit| {
        lend(|region| {
            let mut board = Orin::with_context(region, our_files());
            prepare(&mut board);
            board.kernels = Some(invented(&fakes));
            let end = run(&mut board, limit);
            board.region = None;
            assert_eq!(end, End::CutThePower, "{}", board.text());
            board
        })
    };
    // Addresses are other ones in every run.
    let deeds = |board: &Orin| -> Vec<_> {
        let events = board.events().into_iter().filter_map(|event| match event {
            Read(offset) => Some((0, offset)),
            Wrote(offset, _) => Some((1, offset)),
            _ => None,
        });
        events.collect()
    };
    let old = run(usual(), 8);
    let new = run(all_kernels(), 8);
    assert_eq!(deeds(&old), deeds(&new));
    assert_eq!(old.text().lines().count(), new.text().lines().count());
    assert!(!new.text().contains("GPU step 9"));
    // An image without it: step 8, and a word why.
    let old = run(usual(), 9);
    assert_eq!(deeds(&old), deeds(&new));
    let all = old.text();
    assert!(all.contains(
        "NOTE: step 9 needs the kernel for matrix products: there is no mv_panel in it. Nothing \
         beyond step 8 is done"
    ));
    assert!(all.contains("GPU step 8 of 8 done"), "{all}");
    // With it the GPU is watched as before.
    let new = run(all_kernels(), 9);
    has(
        &new,
        "GPU step 9 of 9 done\nNow the GPU is watched for 120 s",
    );
    has(&new, "watched for 120 of 120 s: guard bands and the 4 MiB");
}

/// Up to the first doorbell of step 9 nothing of the chip notices the limit.
#[test]
fn the_steps_before_do_the_same_with_a_limit_of_9() {
    let deeds = |limit| {
        lend(|region| {
            let mut board = Orin::with_context(region, our_files());
            prepare(&mut board);
            assert!(go_through(&mut board, limit).is_ok());
            board.region = None;
            let events = board.events();
            let last = events.iter().enumerate().filter(|(_, e)| **e == DOORBELL);
            // Two marks, the two of step 6, and the launches of step 8.
            let (end, _) = last.clone().nth(1 + BEFORE).unwrap();
            let events = events[..end].iter().filter_map(|event| match event {
                Read(offset) => Some((0, *offset)),
                Wrote(offset, _) => Some((1, *offset)),
                _ => None,
            });
            events.collect::<Vec<_>>()
        })
    };
    assert_eq!(deeds(8), deeds(9));
}

#[test]
fn only_the_kernel_as_we_know_it() {
    use Kind::{Address, Number};
    assert_eq!(check_kernel(&our_kernels()), Ok(()));
    let with = |other: Fake| {
        let mut all = usual();
        all.push(other);
        check_kernel(&invented(&all)).unwrap_err()
    };
    let right = [Address, Address, Address, Number, Number];
    assert!(check_kernel(&invented(&usual()))
        .unwrap_err()
        .contains("no mv_panel"));
    assert!(with(fake("mv_panel", 256, 8, &right[..4])).contains("parameters"));
    assert!(with(fake("mv_panel", 0xfc00, 8, &right)).contains("too long"));
    let mut shared = product();
    shared.shared = 16;
    assert!(with(shared).contains("shared memory or barriers"));
    let mut barriers = product();
    barriers.barriers = 1;
    assert!(with(barriers).contains("shared memory or barriers"));
}

/// Results that no rounding explains. Each kind of mistake that a kernel for
/// this layout can make, and results of other launches.
#[test]
fn results_that_are_too_far_off_end_the_step() {
    let far =
        |count: &str, row: usize| format!("{count} results are too far off, first row {row}: ");
    let cases = [
        // 256 rows in the first, 512 in the others.
        (
            1,
            FIRST,
            Fault::Other(Slip::Row(77)),
            far("1 of 256", 77),
            "1 rows are wrong, in 1 of 2 blocks",
        ),
        (
            3,
            MANY,
            Fault::Other(Slip::Row(511)),
            far("1 of 512", 511),
            "1 rows are wrong, in 1 of 4 blocks",
        ),
        (
            1,
            FIRST,
            Fault::Other(Slip::Swapped),
            far("256 of 256", 0),
            "in 2 of 2 blocks",
        ),
        (
            4,
            MANY,
            Fault::Other(Slip::ByRows),
            String::from(" of 512 results are too far off, "),
            "in 4 of 4 blocks",
        ),
        (
            41,
            MANY,
            Fault::Other(Slip::Sign(300, 5)),
            far("1 of 512", 300),
            "1 rows are wrong",
        ),
        (
            2,
            MANY,
            Fault::Other(Slip::Block(2)),
            far("128 of 512", 256),
            "128 rows are wrong, in 1 of 4 blocks",
        ),
        // The vector that comes next in memory: the answer says which.
        (
            1,
            FIRST,
            Fault::Other(Slip::Input(0x2000)),
            far("256 of 256", 0),
            "all of them are the right ones for vector 1",
        ),
        (
            8,
            MANY,
            Fault::Other(Slip::Input(0x4000)),
            String::from(" results are too far off"),
            " with vector 3: ",
        ),
        (
            30,
            MANY,
            Fault::Old,
            String::from(" results are too far off"),
            "rows are wrong",
        ),
        (
            7,
            MANY,
            Fault::Number(0, 1 << 31),
            far("1 of 256", 0),
            "row 0: ",
        ),
        (
            7,
            MANY,
            Fault::Number(255, 0x7f80_0000),
            far("1 of 256", 255),
            "row 255: ",
        ),
        (
            1,
            FIRST,
            Fault::Nothing,
            String::from("its mark is there, and no result. "),
            "its first results, at GPU address 0x10101000: ",
        ),
        (
            2,
            MANY,
            Fault::Nothing,
            String::from("its mark is there, and no result. "),
            "its first results, at GPU address 0x1010b000: ",
        ),
    ];
    let numbers: Vec<_> = (0..cases.len()).collect();
    each_of(&numbers, |number| {
        let (launch, part, wrong, why, more) = &cases[number];
        let result = fault(*launch, *wrong);
        let all = BEFORE + launch;
        // A part of the text where the count is not known here.
        let line = text(&result.0);
        let line = line
            .lines()
            .find(|line| line.starts_with("Step 9 has failed"));
        let line = line.unwrap_or_else(|| panic!("{}", text(&result.0)));
        assert!(
            line.contains(&format!("{part}launch {all}: ")) && line.contains(why.as_str()),
            "{line}"
        );
        failed(&result, &line["Step 9 has failed ".len()..]);
        has(&result.0, more);
        has(
            &result.0,
            &format!("the last launch is number {all} of 242. Its mark: 0x5a08"),
        );
        assert_eq!(bells(&result.0), *launch);
        // It has looked for 50 times 5 ms whether they still come.
        has(&result.0, "Looking whether they still come\nafter ");
        has(&result.0, " ms more still not right: ");
        has(
            &result.0,
            "what the kernels read, and all memory between their results, is as it was",
        );
        has(&result.0, "stopped after ");
    });
}

/// Right results after the mark are a failure, too, but another one than wrong
/// results, and the log of the one visit says which.
#[test]
fn late_results_are_told_from_wrong_ones() {
    let cases = [
        // All of them, and one of them: soon, and long after it.
        (1, FIRST, Fault::Late(3000), 0, "1 of 2 blocks", false),
        (3, MANY, Fault::Late(100_000), 0, "", false),
        (
            3,
            MANY,
            Fault::LateNumber(77, 3000),
            77,
            "1 rows are wrong, in 1 of 4 blocks",
            true,
        ),
        (
            41,
            MANY,
            Fault::LateNumber(511, 200_000),
            511,
            "1 rows are wrong, in 1 of 4",
            true,
        ),
    ];
    each_of(&cases, |(launch, part, wrong, row, detail, is_one)| {
        let result = fault(launch, wrong);
        failed(
            &result,
            &format!(
                "{part}launch {}: the kernel ended after its report: at the first look number \
                 {row} was not there, a moment later all are right",
                BEFORE + launch
            ),
        );
        has(&result.0, "THEY CAME LATE: after ");
        if is_one {
            has(&result.0, detail);
        }
        assert!(!text(&result.0).contains("still not right"));
        assert_eq!(bells(&result.0), launch);
    });
    // Later than anybody looks.
    let result = fault(3, Fault::LateNumber(77, 900_000));
    failed(
        &result,
        &format!("{MANY}launch 204: 1 of 512 results are too far off, first row 77: "),
    );
}

/// Near enough, but not the CPU's bits: no failure, and always told.
#[test]
fn other_bits_are_told_and_not_judged() {
    let result = fault(1, Fault::Number(200, 1));
    passed(&result, 40);
    has(
        &result.0,
        "NOTE: launch 202, 256x1024: BITS DIFFER from the CPU's in 1 of 256 rows, first row 200. ",
    );
    has(
        &result.0,
        "the first product: bits equal to the CPU's in 0 of 1. ",
    );
    let result = kernels(|kernels| {
        kernels.faults = (BEFORE..BEFORE + 41)
            .map(|l| (l, Fault::Other(Slip::Order)))
            .collect();
    });
    passed(&result, 0);
    // The lowest bit of one weight: found, by one of the two.
    for column in [0, 6, 1023] {
        let result = fault(41, Fault::Other(Slip::Lowest(9, column)));
        let all = text(&result.0);
        assert!(
            all.contains("BITS DIFFER") || all.contains("too far off, first row 9: "),
            "{all}"
        );
    }
}

#[test]
fn a_mark_that_does_not_come_or_is_wrong() {
    let cases = [
        (
            1,
            FIRST,
            Fault::Mark(EVER, 0),
            "its mark did not come in 1000 ms. ",
        ),
        (
            1,
            FIRST,
            Fault::NeverEnds,
            "its mark did not come in 1000 ms. ",
        ),
        (
            20,
            MANY,
            Fault::NeverEnds,
            "its mark did not come in 1000 ms. ",
        ),
        (
            2,
            MANY,
            Fault::Mark(0, 8),
            "its mark is 0x5a0800c3, wanted 0x5a0800cb",
        ),
        (
            5,
            MANY,
            Fault::Error(0x50_4fb0, 0x17, false),
            "its mark did not come",
        ),
    ];
    each_of(&cases, |(launch, part, wrong, why)| {
        let result = fault(launch, wrong);
        failed(&result, &format!("{part}launch {}: {why}", BEFORE + launch));
        assert_eq!(bells(&result.0), launch);
        let ends = !matches!(wrong, Fault::NeverEnds | Fault::Error(..));
        assert_eq!(text(&result.0).contains("NOT stopped after"), !ends);
    });
    // A mark that is early comes before the results: a kernel that takes 2.7 ms.
    let result = kernels(|kernels| {
        kernels.bytes_each = 100;
        kernels.faults = vec![(BEFORE, Fault::Early)];
    });
    failed(
        &result,
        &format!(
            "{FIRST}launch 202: the kernel ended after its report: at the first look number 0 \
                was not there"
        ),
    );
    // Found by the one look after the end of the wait.
    let result = go(|board| {
        board.boundary_takes = 2000;
        board.chip.borrow_mut().at_step_7 = Some(Box::new(|chip: &mut Chip| {
            let kernels = &mut chip.copy.as_mut().unwrap().kernels;
            kernels.faults = vec![(BEFORE, Fault::Mark(1_001_000, 0))];
        }));
    });
    failed(
        &result,
        &format!("{FIRST}launch 202: its mark came too late, after 100"),
    );
}

#[test]
fn what_a_product_writes_elsewhere_ends_the_step() {
    let beside = "the memory beside the products changed, first at byte ";
    let cases = [
        // Before the result, right behind it, and at the end of its place.
        (1, FIRST, 0x1010_0ff8, "launch 202: ", beside),
        (1, FIRST, 0x1010_1400, "launch 202: ", beside),
        (3, MANY, 0x1010_9ffc, "launch 204: ", beside),
        // The other place: with the next look at everything.
        (1, FIRST, 0x1010_b000, "launch 202: ", beside),
        // What the page tables should refuse.
        (
            1,
            FIRST,
            0x1020_0000,
            "launch 202: ",
            "the weights changed, first at byte 0x0",
        ),
        (
            30,
            MANY,
            0x10e3_fff8,
            "launch 232: ",
            "the weights changed, first at byte 0xc3fff8",
        ),
        (
            1,
            FIRST,
            0x100e_0004,
            "launch 202: ",
            "the vectors changed, first at byte 0x4",
        ),
        (
            41,
            MANY,
            0x100e_f000,
            "launch 242: ",
            "the vectors changed, first at byte 0xf000",
        ),
        // The memory of step 8.
        (
            1,
            FIRST,
            0x1009_1000,
            "launch 202: ",
            "a result has changed",
        ),
        (
            1,
            FIRST,
            0x1006_4000,
            "launch 202: ",
            "what the kernels read has changed",
        ),
        (
            1,
            FIRST,
            0x1000_0800,
            "launch 202: ",
            "the launch's code, byte 0x800",
        ),
    ];
    each_of(&cases, |(launch, part, place, number, why)| {
        let result = fault(launch, Fault::Stray(place, 4));
        failed(&result, &format!("{part}{number}{why}"));
    });
}

/// Faster or slower memory, whatever its rate is said to be, decides nothing.
#[test]
fn speed_is_only_told() {
    use super::simulator::Treatment;
    for (bytes, rate, line) in [
        (1000, 204_000_000, " at most. 0.9"),
        (100, 204_000_000, " at most. 0.09"),
        (30_000, 2_133_000_000_u32, "memory 2133000000 Hz"),
        (60_000, 3_199_000_000, "memory 3199000000 Hz"),
    ] {
        let result = go(|board| {
            let mut chip = board.chip.borrow_mut();
            // The memory's rate, from step 6 on.
            chip.treat_in_step_6 = Some((22, 0x100_0000 | 31, Treatment::Answer([rate, 0])));
            chip.at_step_7 = Some(Box::new(move |chip: &mut Chip| {
                chip.copy.as_mut().unwrap().kernels.bytes_each = bytes;
            }));
        });
        passed(&result, 41);
        has(&result.0, line);
    }
}

#[test]
fn the_gate_and_the_limits_of_the_step() {
    let (good, _) = go(|_| {});
    let doorbell = |launch: usize| {
        let chip = good.chip.borrow();
        let is_access = |event: &&Event| matches!(event, Read(_) | Wrote(..));
        let events = chip.events.iter().filter(is_access);
        let mut bells = events.zip(&chip.times).filter(|(e, _)| **e == DOORBELL);
        *bells.nth(1 + BEFORE + launch).unwrap().1
    };
    for (launch, part) in [(2, MANY), (20, MANY)] {
        let time = doorbell(launch - 1) + 20;
        let result = go(|board| board.refuse_at = Some((time, Reason::TooHot)));
        failed(
            &result,
            &format!("{part}no new work is accepted: the chip is too hot"),
        );
        assert_eq!(bells(&result.0), launch - 1);
        has(&result.0, "its doorbell was not rung, ");
        // The words after the first one are still of their part.
        let part = if launch == 2 { FIRST } else { part };
        let result = go(|board| board.stop_at = Some((time, Reason::FanStopped)));
        failed(&result, &format!("{part}told to stop: the fan"));
    }
    // Its own limit, and only its own.
    let from = doorbell(1);
    let result = go(|board| {
        board.boundary_takes = 90_000;
        board.boundary_slow_from = from;
    });
    has(&result.0, "it took longer than 20000 ms");
    assert_eq!(result.1, Err(UNKNOWN));
}

/// Before the first launch, too: the memory that the numbers were written to.
#[test]
fn numbers_that_are_not_there_start_nothing() {
    let (good, _) = go(|_| {});
    let said = |line: &str| {
        let events = good.events();
        let is_it = |e: &Event| matches!(e, Announced(l) | Said(l) if l.contains(line));
        assert!(events.iter().any(is_it), "{line}");
    };
    said("made-up weights and 4 vectors: written in ");
    said("KiB of the GPU's memory are free");
    // Something stops the work while they are made.
    let time = {
        let chip = good.chip.borrow();
        let is_access = |event: &&Event| matches!(event, Read(_) | Wrote(..));
        let before = chip
            .events
            .iter()
            .take_while(|e| !matches!(e, Said(line) if line.starts_with("made-up weights")));
        chip.times[before.filter(is_access).count() - 1]
    };
    let result = go(|board| board.stop_at = Some((time, Reason::TooHot)));
    failed(
        &result,
        "with the numbers for the matrix products: told to stop: the chip is too hot",
    );
    assert_eq!(bells(&result.0), 0);
}

const NUMBERS: Numbers = Numbers::new(0x1234_5678_9abc);

/// The numbers are in the ranges for which the CPU's sums are exact, and all of
/// their bits are in use.
#[test]
fn the_numbers_are_those_of_the_plan() {
    let (mut ones, mut zeros) = (0, 0);
    for at in 0..100_000 {
        let word = NUMBERS.word(at);
        ones |= word;
        zeros |= !word;
        for shift in [0, 16, 32, 48] {
            let exponent = word >> (shift + 7) & 0xff;
            assert!((118..=125).contains(&exponent), "{word:#x}");
        }
        let input = NUMBERS.input(3, at % 2048);
        assert!(matches!(input >> 23 & 0xff, 126 | 127), "{input:#x}");
    }
    // Bits 11 to 13 of a weight are ones in every exponent there is.
    assert_eq!(
        ones,
        u64::from_le_bytes([0xff, 0xbf].repeat(4).try_into().unwrap())
    );
    assert_eq!(zeros & 0x83ff, 0x83ff);
}

/// For these numbers the sum in f64, rounded once, is the fused operation.
#[test]
fn the_sum_in_f64_is_the_fused_one() {
    let mut sum = 0f32;
    for at in 0..1_000_000 {
        let word = NUMBERS.word(at);
        let weight = f32::from_bits((word as u32) << 16);
        let x = f32::from_bits(NUMBERS.input(at % 4, at));
        let ours = (f64::from(weight) * f64::from(x) + f64::from(sum)) as f32;
        assert_eq!(ours.to_bits(), weight.mul_add(x, sum).to_bits(), "{at}");
        sum = if at % 512 == 511 { 0.0 } else { ours };
    }
}

#[test]
fn what_is_near_enough() {
    let g = limit(1024);
    assert!((1.53e-5..1.55e-5).contains(&g), "{g}");
    assert!((3.05e-5..3.07e-5).contains(&limit(2048)));
    let answer = Answer {
        result: 1.0,
        exact: 1.0,
        size: 100.0,
    };
    // 100 times the limit: 0.00154.
    for (value, is_near) in [
        (1.0, true),
        (1.0015, true),
        (0.9985, true),
        (1.0016, false),
        (0.9984, false),
        (-1.0, false),
        (f32::NAN, false),
        (f32::INFINITY, false),
        (f32::NEG_INFINITY, false),
    ] {
        assert_eq!(answer.accepts(value.to_bits(), g), is_near, "{value}");
    }
    assert_eq!(SHAPES.iter().map(|shape| shape.rows).max(), Some(6272));
}

#[test]
fn the_file_asks_for_a_case_or_for_nothing() {
    for good in [None, Some(&b"1"[..]), Some(b"1\r\n"), Some(b" 1 ")] {
        assert_eq!(parse_matrix(good), Ok(Case::Products));
    }
    assert_eq!(parse_matrix(Some(b"2\n")), Ok(Case::Minute));
    assert_eq!(parse_matrix(Some(b"3")), Ok(Case::Window));
    let long = [b'1'; MAX_MATRIX_FILE + 1];
    for wrong in [
        &b""[..],
        b" ",
        b"0",
        b"4",
        b"11",
        b"23",
        b"1x",
        b"yes",
        &long,
    ] {
        let why = Err("the file for step 9 must say 1, 2 or 3");
        assert_eq!(parse_matrix(Some(wrong)), why);
    }
}
