// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step 8 on the simulated board.

extern crate std;

use alloc::collections::BTreeMap;
use alloc::{boxed::Box, format, string::String, vec, vec::Vec};
use std::sync::OnceLock;

use smallaios_kernel::work_gate::Reason;

use super::copy::{Case, Choice};
use super::copy_simulator::{Copy, Place, C0, EVER, L0, P0};
use super::copy_tests::{each_of, of_pmu, FENCES, FLAGS};
use super::first_context_tests::our_files;
use super::image::{Image, Kind};
use super::image_tests::{code_of, fake, invented, usual, Fake};
use super::region::tests::lend;
use super::regs;
use super::simulator::Event::{self, Announced, Read, Said, Wrote};
use super::simulator::{Chip, Orin, SECOND};
use super::steps::{go_through, highest_step, parse_limit, run, End, LimitError};
use super::vector::{
    a, b, check_kernels, judge, warp_error, Pace, Right, Task, Wrong, LAUNCHES, NUMBERS,
};
use super::vector_simulator::{Fault, Kernels, Program};

const UNKNOWN: End = End::SwitchOff("a GPU step failed after it had changed the GPU");
const STRAY: End = End::SwitchOff("a write outside the GPU's memory");
const DOORBELL: Event = Wrote(0xbb_0090, 1);
/// An error answer.
const NO: u32 = 0xbadf_5040;

type Result8 = (Orin, Result<bool, End>);

fn our_kernels() -> Image<'static> {
    static IMAGE: OnceLock<Image<'static>> = OnceLock::new();
    *IMAGE.get_or_init(|| invented(&usual()))
}

fn prepare(board: &mut Orin) {
    board.kernels = Some(our_kernels());
    let of = |name: &str| code_of(usual().iter().find(|fake| fake.name == name).unwrap());
    let programs = vec![
        (of("vector_add"), Program::Add),
        (of("write_last"), Program::Last),
    ];
    board.chip.borrow_mut().at_step_8 = Some(programs);
}

/// Steps 1 to 8 without the watch.
fn go(change: impl FnOnce(&mut Orin)) -> Result8 {
    lend(|region| {
        let mut board = Orin::with_context(region, our_files());
        prepare(&mut board);
        change(&mut board);
        let end = go_through(&mut board, 8).map(|running| running.is_some());
        board.region = None;
        (board, end)
    })
}

/// The same with a change of the chip when step 7 begins.
fn with(change: impl FnOnce(&mut Chip) + 'static) -> Result8 {
    go(|board| board.chip.borrow_mut().at_step_7 = Some(Box::new(change)))
}

fn host(change: impl FnOnce(&mut Copy) + 'static) -> Result8 {
    with(|chip| change(chip.copy.as_mut().unwrap()))
}

fn kernels(change: impl FnOnce(&mut Kernels) + 'static) -> Result8 {
    host(|host| change(&mut host.kernels))
}

/// One launch, counted from 1, goes wrong.
fn fault(launch: usize, fault: Fault) -> Result8 {
    kernels(move |kernels| kernels.faults = vec![(launch - 1, fault)])
}

fn text(board: &Orin) -> String {
    let all = board.text();
    let start = all.find("GPU step 8: ");
    all[start.unwrap_or_else(|| panic!("no step 8:\n{all}"))..].into()
}

#[track_caller]
fn has(board: &Orin, wanted: &str) {
    let all = text(board);
    assert!(all.contains(wanted), "no '{wanted}' in:\n{all}");
}

#[track_caller]
fn has_not(board: &Orin, wanted: &str) {
    let all = text(board);
    assert!(!all.contains(wanted), "'{wanted}' in:\n{all}");
}

fn step_8(board: &Orin) -> Vec<Event> {
    let mut events = board.events();
    let first = |e: &Event| matches!(e, Said(line) if line.starts_with("GPU step 8: "));
    let start = events.iter().position(first).expect("no step 8");
    events.split_off(start)
}

fn is_access(event: &&Event) -> bool {
    matches!(event, Read(_) | Wrote(..))
}

fn no_long_gap(board: &Orin) {
    let begins = {
        let chip = board.chip.borrow();
        let after = step_8(board).iter().filter(is_access).count();
        chip.times[chip.times.len() - after]
    };
    let looks = board.boundaries.windows(2).filter(|pair| pair[1] >= begins);
    let longest = looks.map(|pair| pair[1] - pair[0]).max().unwrap();
    assert!(longest < SECOND / 10, "{longest} us:\n{}", text(board));
}

const PASS: &str = "OUR KERNELS RUN ON THE GPU: 201 of 201 launches right, all results compared. ";

#[track_caller]
fn passed((board, end): &Result8) {
    assert_eq!(*end, Ok(true), "{}", text(board));
    has(board, PASS);
    has(board, "GPU step 8 of 8 done");
    let all = board.text();
    assert!(all.contains("GPU step 7 of 8 done. Its channel stays"));
    assert!(!all.contains("FAILED"), "{all}");
    assert!(!all.contains("has failed"), "{all}");
    let chip = board.chip.borrow();
    assert_eq!(chip.flags, [0; 3]);
    let host = chip.copy.as_ref().unwrap();
    assert_eq!((host.doorbells, &host.submits[..]), (203, &[2, 0][..]));
    drop(chip);
    no_long_gap(board);
}

#[track_caller]
fn passed_with(result: &Result8, note: &str) {
    passed(result);
    has(&result.0, note);
}

fn writes(events: &[Event]) -> Vec<(u32, u32)> {
    let written = events.iter().filter_map(|event| match event {
        Wrote(offset, value) if !of_pmu(*offset) => Some((*offset, *value)),
        _ => None,
    });
    written.collect()
}

/// Failed for this reason and for good: a report, one try to stop the channel,
/// no launch after it, and the board goes off.
#[track_caller]
fn failed_with((board, end): &Result8, why: &str, wanted: End) {
    has(board, &format!("Step 8 has failed {why}"));
    let reason = &why[why.find(": ").unwrap() + 2..];
    has(board, &format!("GPU step 8 of 8 FAILED: {reason}"));
    has_not(board, "OUR KERNELS RUN");
    assert_eq!(*end, Err(wanted), "{}", text(board));
    let all = text(board);
    assert_eq!(all.matches("Step 8 has failed").count(), 1, "{all}");
    let report = &all[all.find("Step 8 has failed").unwrap()..];
    assert!(report.contains("flags left by step 8: ring"), "{all}");
    assert!(report.contains(">> read the SMs, at 0x504730"), "{all}");
    assert!(report.contains("0x10a0f4 PMU state: "));
    let last = all.lines().last().unwrap();
    assert!(last.ends_with("STILL ON appears: CUT THE POWER AT ONCE"));

    let events = step_8(board);
    let is_failure = |e: &Event| matches!(e, Said(line) if line.starts_with("Step 8 has failed"));
    let at = events.iter().position(is_failure).unwrap();
    let (before, after) = (writes(&events[..at]), writes(&events[at..]));
    let new = |(offset, _): &&(u32, u32)| {
        !matches!(
            *offset,
            0x1100 | 0x12_004c | 0x7_0000 | 0x7_0010 | 0x40_9b00
        ) && ![C0, L0 + 0x94, L0 + 0x98].contains(offset)
            && !matches!(*offset, P0..0x4_1000)
    };
    assert_eq!(after.iter().find(new), None, "{all}");
    let was_off = before.contains(&(L0 + 0x88, 0));
    assert!(after.contains(&(L0 + 0x98, 0)) || was_off, "{all}");
    no_long_gap(board);
}

#[track_caller]
fn failed(result: &Result8, why: &str) {
    failed_with(result, why, UNKNOWN);
}

const FIRST: &str = "with the first vector_add: ";
const MANY: &str = "with the 100 launches of vector_add: ";
const LONG: &str = "with the 100 launches of write_last: ";
const STOP: &str = "with the stop of the channel, after both marks: ";

/// Where result number `place` begins for the GPU.
fn place_of(launch: usize) -> u64 {
    0x1009_1000 + 0x6000 * ((launch - 1) % 8) as u64
}

/// The time of a launch's doorbell in a good run.
fn doorbell(board: &Orin, launch: usize) -> u64 {
    let chip = board.chip.borrow();
    let events = chip.events.iter().filter(is_access);
    let mut bells = events.zip(&chip.times).filter(|(e, _)| **e == DOORBELL);
    *bells.nth(1 + launch).unwrap().1
}

#[test]
fn a_good_run_makes_exactly_these_launches() {
    let result = go(|_| {});
    passed_with(&result, "Error words not seen: 0");
    let board = result.0;
    has(&board, "vector_add, the first time: 1 of 1 right. ");
    has(&board, "vector_add, 100 times: 100 of 100 right. ");
    has(&board, "write_last, the 99 long ones: 99 of 99 right. ");
    has(
        &board,
        "it has read 203 entries of its ring\ncode, constants",
    );
    has_not(&board, "NOTE");

    // Each launch: one doorbell, then the three flushes, and nothing else.
    let launch = [(0xbb_0090, 1), (0x7_0000, 1), (0x7_0010, 1), (0x7_0000, 1)];
    let writes = writes(&step_8(&board));
    let (launches, rest) = writes.split_at(4 * LAUNCHES);
    assert!(launches.chunks(4).all(|chunk| chunk == launch));
    let rest_of_all = [
        (C0, 3),
        (L0 + 0x98, 0x0100_0001),
        (C0, 0xffff_ffff),
        (L0 + 0x88, 0),
        (0x7_0000, 1),
        (0x7_0010, 1),
        (0x7_0000, 1),
    ];
    assert_eq!(rest, rest_of_all);

    let chip = board.chip.borrow();
    let launches = &chip.copy.as_ref().unwrap().kernels.launches;
    assert_eq!(launches.len(), 201);
    for (from, (program, addresses, count)) in launches[..101].iter().enumerate() {
        let a = 0x1006_4000 + 4 * from as u64;
        let wanted = [a, 0x1006_8000, place_of(from + 1)];
        assert_eq!(
            (*program, &addresses[..], *count),
            (Program::Add, &wanted[..], 1024)
        );
    }
    // From launch to launch more, until one takes 20 ms: here 100 000 rounds.
    let rounds: Vec<u32> = launches[101..].iter().map(|launch| launch.2).collect();
    assert_eq!(rounds[0], 1000);
    assert!(rounds[1] > 50_000 && rounds[4] > 97_000, "{rounds:?}");
    assert!(rounds.is_sorted() && rounds[99] <= 100_000, "{rounds:?}");
    has(
        &board,
        &format!("the last write_last did {} rounds", rounds[99]),
    );
    for (number, (program, addresses, _)) in launches.iter().enumerate().skip(101) {
        assert_eq!(
            (*program, &addresses[..]),
            (Program::Last, &[place_of(number + 1)][..])
        );
    }
}

/// With a lower limit nobody notices that there are kernels.
#[test]
fn a_limit_of_7_is_as_it_was() {
    let run = |has_kernels: bool, limit| {
        lend(|region| {
            let mut board = Orin::with_context(region, our_files());
            if has_kernels {
                prepare(&mut board);
            }
            let end = run(&mut board, limit);
            let base = board.region.take().unwrap().base();
            (board, end, base)
        })
    };
    let without_addresses = |(board, end, _): &(Orin, End, u64)| {
        assert_eq!(*end, End::CutThePower);
        let events = board.events().into_iter().filter_map(|event| match event {
            Read(offset) => Some((0, offset, 0)),
            Wrote(offset, _) => Some((1, offset, 0)),
            _ => None,
        });
        (events.collect::<Vec<_>>(), board.text().lines().count())
    };
    let without = run(false, 7);
    assert!(without.0.text().contains("GPU step 7 of 7 done"));
    assert!(without
        .0
        .text()
        .contains("Error words not seen: 0. No kernel ran"));
    let good = without_addresses(&without);
    assert_eq!(without_addresses(&run(true, 7)), good);

    // Without kernels step 7 is the last one.
    let without = run(false, 8);
    let all = without.0.text();
    let note = "NOTE: step 8 needs our kernels: they are not there. Nothing beyond step 7 is done";
    assert!(all.contains(note), "{all}");
    assert!(all.contains("GPU step 7 of 7 done") && !all.contains("GPU step 8"));
    assert_eq!(without_addresses(&without).0, good.0);

    // And with them the GPU is watched as before.
    let (board, end, _) = run(true, 8);
    assert_eq!(end, End::CutThePower);
    has(
        &board,
        "GPU step 8 of 8 done\nNow the GPU is watched for 120 s",
    );
    has(
        &board,
        "watched for 120 of 120 s: guard bands and the 4 MiB",
    );
}

#[test]
fn the_step_file_may_say_8() {
    assert_eq!(parse_limit(b"8\r\n"), Ok(8));
    assert_eq!(parse_limit(b"9"), Ok(9));
    assert_eq!(parse_limit(b"11"), Err(LimitError::TooHigh(11)));
    assert_eq!(highest_step(8, Choice::USUAL), 8);
    let mut choice = Choice::USUAL;
    choice.case = Case::NotCleaned;
    assert_eq!(highest_step(8, choice), 6);
}

/// Kernels that are not ours stop step 8 before the GPU has power.
#[test]
fn only_the_two_kernels_as_we_know_them() {
    use Kind::{Address, Number};
    assert_eq!(check_kernels(&our_kernels()), Ok(()));
    let with = |number: usize, other: Fake| {
        let mut all = usual();
        all[number] = other;
        check_kernels(&invented(&all)).unwrap_err()
    };
    let adds = [Address, Address, Address, Number];
    assert!(with(0, fake("other", 128, 8, &[Address, Number])).contains("there is no"));
    assert!(with(1, fake("vector_ad", 128, 8, &adds)).contains("there is no"));
    assert!(with(0, fake("write_last", 128, 8, &[Address, Address])).contains("parameters"));
    assert!(with(1, fake("vector_add", 128, 8, &adds[..3])).contains("parameters"));
    assert!(with(1, fake("vector_add", 0x1_0000, 8, &adds)).contains("too long"));
    let mut shared = fake("vector_add", 128, 8, &adds);
    shared.shared = 16;
    assert!(with(1, shared).contains("shared memory or barriers"));
    let mut barriers = fake("write_last", 128, 8, &[Address, Number]);
    barriers.barriers = 1;
    assert!(with(0, barriers).contains("shared memory or barriers"));
}

/// Step 7 fails as before, and no kernel is started.
#[test]
fn a_failure_of_step_7_starts_no_kernel() {
    let (board, end) = host(|host| host.marks[1].0 = EVER);
    assert_eq!(end, Err(UNKNOWN));
    let all = board.text();
    assert!(
        all.contains("Step 7 has failed with the second commands"),
        "{all}"
    );
    assert!(all.contains("GPU step 7 of 8 FAILED: mark C2 did not come"));
    assert!(!all.contains("GPU step 8") && !all.contains("the last launch"));
    let bells = board.events().iter().filter(|e| **e == DOORBELL).count();
    assert_eq!(bells, 2);
}

#[test]
fn results_that_are_not_right_end_the_step() {
    let nothing = "its mark is there, and no result. The kernel ran, or not, and wrote nothing";
    let early = |first: usize| {
        format!(
            "the kernel ended after its report: at the first look number {first} was not there, \
             a moment later all are right"
        )
    };
    let cases = [
        (1, FIRST, Fault::Nothing, nothing.into()),
        (2, MANY, Fault::Nothing, nothing.into()),
        (102, LONG, Fault::Nothing, nothing.into()),
        (
            1,
            FIRST,
            Fault::Number(0, 1),
            "1 of 1024 results are wrong, first number 0: ".into(),
        ),
        (
            1,
            FIRST,
            Fault::Number(511, 1 << 31),
            "1 of 1024 results are wrong, first number 511".into(),
        ),
        (
            50,
            MANY,
            Fault::Number(1023, 1),
            "1 of 1024 results are wrong, first number 1023".into(),
        ),
        (
            201,
            LONG,
            Fault::Number(1023, 1),
            "1 of 1024 results are wrong, first number 1023".into(),
        ),
        (
            40,
            MANY,
            Fault::Old,
            "1024 of 1024 results are wrong, first number 0: ".into(),
        ),
        (
            103,
            LONG,
            Fault::Old,
            "of 1024 results are wrong, first number ".into(),
        ),
        (1, FIRST, Fault::Late(2000), early(0)),
        (150, LONG, Fault::Late(2000), early(0)),
        (201, LONG, Fault::LateNumber(700, 2000), early(700)),
        // As long as the longest kernel may run, and longer.
        (150, LONG, Fault::Late(110_000), early(0)),
        (150, LONG, Fault::Late(400_000), nothing.into()),
        (
            102,
            LONG,
            Fault::Again(5, 3000),
            "its results were right at first and are not any more, first number 5. ".into(),
        ),
    ];
    let numbers: Vec<_> = (0..cases.len()).collect();
    each_of(&numbers, |number| {
        let (launch, part, wrong, why): &(usize, &str, Fault, String) = &cases[number];
        let result = fault(*launch, *wrong);
        let is_number = why.starts_with("of ");
        if !is_number {
            failed(&result, &format!("{part}launch {launch}: {why}"));
        }
        let board = &result.0;
        has(board, why);
        has(
            board,
            &format!("the last launch is number {launch} of 201. Its mark: 0x5a08"),
        );
        has(
            board,
            &format!(
                "its first results, at GPU address {:#x}: ",
                place_of(*launch)
            ),
        );
        has_not(board, "was still under way");
        has(board, "stopped after ");
        has_not(board, "NOT stopped");
        has(
            board,
            "what the kernels read, and all memory between their results, is as it was",
        );
        let bells = step_8(board).iter().filter(|e| **e == DOORBELL).count();
        assert_eq!(bells, *launch, "a launch after a failure");
    });
}

#[test]
fn a_mark_that_does_not_come_or_is_wrong() {
    let cases = [
        (
            1,
            FIRST,
            Fault::Mark(EVER, 0),
            "its mark did not come in 1000 ms. ",
            true,
        ),
        (
            57,
            MANY,
            Fault::NeverEnds,
            "its mark did not come in 1000 ms. ",
            false,
        ),
        (
            1,
            FIRST,
            Fault::NeverEnds,
            "its mark did not come in 1000 ms. ",
            false,
        ),
        (
            102,
            LONG,
            Fault::NeverEnds,
            "its mark did not come in 1000 ms. ",
            false,
        ),
        (
            2,
            MANY,
            Fault::Mark(0, 8),
            "its mark is 0x5a08000a, wanted 0x5a080002",
            true,
        ),
    ];
    each_of(&cases, |(launch, part, wrong, why, stops)| {
        let result = fault(launch, wrong);
        failed(&result, &format!("{part}launch {launch}: {why}"));
        let entries = format!("it has read {} entries of its ring", launch + 2);
        if why.contains("did not come") {
            has(&result.0, &entries);
        }
        has(
            &result.0,
            if stops {
                "stopped after "
            } else {
                "NOT stopped after "
            },
        );
        assert!(stops != text(&result.0).contains("NOT stopped"));
    });
}

/// Found by the one look after the end of the wait. It is a failure, and the
/// text says that the kernel did end.
#[test]
fn a_mark_that_comes_just_too_late() {
    for (after, why) in [
        (1_001_000, "came too late, after 100"),
        (1_020_000, "did not come in 1000 ms. "),
    ] {
        let result = go(|board| {
            // A look at the temperature comes before the last one.
            board.boundary_takes = 2000;
            board.chip.borrow_mut().at_step_7 = Some(Box::new(move |chip: &mut Chip| {
                let kernels = &mut chip.copy.as_mut().unwrap().kernels;
                kernels.faults = vec![(0, Fault::Mark(after, 0))];
            }));
        });
        failed(&result, &format!("{FIRST}launch 1: its mark {why}"));
    }
}

/// An SM that stops a kernel says why.
#[test]
fn the_report_explains_a_warp_error() {
    let result = fault(1, Fault::Error(0x50_4fb0, 0x17, false));
    failed(&result, &format!("{FIRST}launch 1: its mark did not come"));
    has(
        &result.0,
        "0x504fb0 SM warp error, SM 1: 0x00000017: a memory fault",
    );
    let result = fault(30, Fault::Error(0x50_4730, 0xe, true));
    failed(
        &result,
        &format!("{MANY}launch 30: its mark is there, and no result"),
    );
    has(
        &result.0,
        "0x504730 SM warp error, SM 0: 0x0000000e: an address out of range",
    );
    assert_eq!(warp_error(0), "no error of a warp");
    assert_eq!(warp_error(0x1_0000 | 9), warp_error(9));
}

/// Each error word, in each part: results that are right do not help.
#[test]
fn an_error_word_that_is_new_ends_the_step() {
    let mut cases = vec![
        // While it waits for a mark, or right after.
        (1, FIRST, 0x10_0e60, 1),
        (60, MANY, L0 + 0x100, 1 << 12),
        (150, LONG, P0 + 0x108, 1 << 5),
    ];
    for word in [
        0x40_0108, 0x40_4000, 0x40_7020, 0x50_2c90, 0x50_4508, 0x50_5d08, 0x50_4730, 0x50_47b0,
        0x50_4734, 0x50_5fb4, 0x50_57b0,
    ] {
        cases.extend([
            (1, FIRST, word, 0x40),
            (60, MANY, word, 0x40),
            (201, LONG, word, 0x40),
        ]);
    }
    cases.push((1, FIRST, 0x40_0100, 1 << 20));
    cases.push((60, MANY, 0x40_9c18, 1 << 19));
    // The highest bit of each kind that counts.
    cases.push((60, MANY, 0x50_4730, 1 << 15));
    cases.push((60, MANY, 0x50_4734, 1 << 12));
    each_of(&cases, |(launch, part, register, bits)| {
        let result = host(move |host| host.events = vec![(launch + 1, 10, register, bits)]);
        failed(
            &result,
            &format!("{part}the GPU reports a fault: {register:#08x} "),
        );
    });
}

/// Bits that name no error, and FECS's error word without an event.
#[test]
fn other_bits_of_the_error_words_are_only_told() {
    let cases = [
        (0x50_4730, 1 << 16),
        (0x50_5fb0, 1 << 24),
        (0x50_4734, 1 << 13),
        (0x50_5fb4, 1),
        (0x40_9818, 0x40),
        (0x40_9c18, 0x40),
        (0x40_9c18, 1 << 21),
    ];
    each_of(&cases, |(register, bits)| {
        let result = host(move |host| host.events = vec![(61, 10, register, bits)]);
        passed_with(&result, &format!("NOTE: {register:#08x} "));
    });
}

/// The mark has said that the engine was idle, so the bit takes no pass away.
#[test]
fn an_engine_that_seems_busy_after_a_mark_is_only_told() {
    let result = host(|host| host.events = vec![(2, 650, 0x40_0700, 1)]);
    passed_with(
        &result,
        "after the last mark: 0x400700 graphics engine status: 0x",
    );
    assert_eq!(text(&result.0).matches("NOTE: still busy 5").count(), 3);
    // An event in this wait still counts.
    let result = host(|host| {
        host.events = vec![(2, 650, 0x40_0700, 1), (2, 200_000, 0x40_0100, 1 << 21)];
    });
    failed(
        &result,
        &format!("{FIRST}the GPU reports a fault: 0x400100"),
    );
}

/// What the chip says of the kind of the saved state is no stray write.
#[test]
fn the_kind_of_the_saved_state_may_be_set_while_kernels_run() {
    let stray = |bits| host(move |host| host.strays = vec![(60, 10, Place::Instance, 0x210, bits)]);
    passed_with(
        &stray(8),
        "NOTE: in the instance block of the channel the bit for the kind",
    );
    failed(
        &stray(0x10),
        &format!("{MANY}the memory of the context is not right: "),
    );
}

/// Before the first launch it is no error of a launch.
#[test]
fn old_error_words_are_only_told() {
    let result = with(|chip| {
        let engine = chip.engine.as_mut().unwrap();
        for word in [0x50_4730, 0x50_47b4, 0x40_7020, 0x50_4508] {
            engine.set(word, 0x101);
        }
    });
    passed_with(&result, "NOTE: 0x504730 SM warp error, SM 0: 0x00000101");
}

#[test]
fn what_a_kernel_writes_elsewhere_ends_the_step() {
    let beside = "the memory beside the results changed, first at byte ";
    let cases = [
        // Page before the result, right behind it, page behind it.
        (1, FIRST, 0x1009_0ffc, beside),
        (60, MANY, place_of(60) + 0x1000, beside),
        (102, LONG, place_of(102) + 0x4004, beside),
        // Far from it: found after the part. A result of another place.
        (1, FIRST, 0x100c_fff8, beside),
        (60, MANY, 0x100c_0000, beside),
        (101, MANY, place_of(100), "launch 101: a result has changed"),
        (1, FIRST, place_of(5) + 8, beside),
        // What the page tables should refuse.
        (
            1,
            FIRST,
            0x1000_0000,
            "launch 1: the launch's code, byte 0x0",
        ),
        (
            60,
            MANY,
            0x1000_0b00,
            "launch 101: the launch's code, byte 0xb00",
        ),
        (
            60,
            MANY,
            0x1006_4000,
            "launch 101: what the kernels read has changed",
        ),
        (
            1,
            FIRST,
            0x1006_819c,
            "launch 1: what the kernels read has changed",
        ),
        (
            201,
            LONG,
            0x1006_0000,
            "launch 201: what the kernels read has changed",
        ),
        (
            60,
            MANY,
            0x1001_0160,
            "launch 101: the launch's constant banks, byte 0x160",
        ),
        (
            1,
            FIRST,
            0x1002_fff8,
            "launch 1: the launch's constant banks, byte 0x1fff8",
        ),
        // Descriptors: the bands, and those that no launch has used.
        (
            1,
            FIRST,
            0x1003_0ff0,
            "launch 1: the launch's bands beside the descriptors",
        ),
        (
            150,
            LONG,
            0x1004_1000,
            "launch 201: the launch's bands beside the descriptors",
        ),
        (
            1,
            FIRST,
            0x1004_0f00,
            "launch 1: the launch's descriptors, byte 0x10f00",
        ),
        // The channel's own.
        (
            1,
            FIRST,
            0x40_0008,
            "the memory of the context is not right: ",
        ),
        (
            1,
            FIRST,
            0x40_0ff8,
            "the memory of the context is not right: ",
        ),
        (
            60,
            MANY,
            0x41_0004,
            "the memory of the context is not right: ",
        ),
        (
            60,
            MANY,
            0x42_0004,
            "the memory of the context is not right: ",
        ),
        (
            201,
            LONG,
            0x850_0000,
            "the memory of the context is not right: ",
        ),
    ];
    each_of(&cases, |(launch, part, place, why)| {
        let result = fault(launch, Fault::Stray(place, 4));
        assert_eq!(result.1, Err(UNKNOWN), "{place:#x}:\n{}", text(&result.0));
        has(&result.0, &format!("Step 8 has failed {part}"));
        has(&result.0, why);
        has_not(&result.0, "OUR KERNELS RUN");
        no_long_gap(&result.0);
    });
}

/// A place that is for the next launches: the second reader finds it, before the
/// doorbell.
#[test]
fn what_lies_where_the_next_launch_goes_is_found() {
    let cases = [
        (0x1001_01f0 + 512 * 9, "constant banks"),
        (0x1003_1000 + 256 * 9, "descriptors"),
        (0x41_0400 + 128 * 40, "something behind them"),
        (0x42_0080 + 64 * 9, "marks"),
        (0x40_0010 + 8 * 40, "ring"),
    ];
    each_of(&cases, |(place, what)| {
        let result = fault(9, Fault::Stray(place, 1));
        failed(&result, &format!("{MANY}launch 10: "));
        has(&result.0, what);
        let bells = step_8(&result.0).iter().filter(|e| **e == DOORBELL).count();
        assert_eq!(bells, 9);
    });
}

/// Beside all memory of the GPU's.
#[test]
fn a_write_into_a_guard_band_counts_most() {
    let result = go(|board| {
        let (start, _) = board.region.as_ref().unwrap().span();
        let change = move |chip: &mut Chip| {
            let kernels = &mut chip.copy.as_mut().unwrap().kernels;
            kernels.faults = vec![(4, Fault::StrayInMemory(start + 8, 1))];
        };
        board.chip.borrow_mut().at_step_7 = Some(Box::new(change));
    });
    assert_eq!(result.1, Err(STRAY), "{}", text(&result.0));
    has(&result.0, "a guard band has changed");
}

/// The hardware may keep its own state in a descriptor, also in a word of which
/// we set other bits. That says nothing about results, so it is only told.
#[test]
fn a_changed_word_of_a_used_descriptor_is_only_told() {
    let result = kernels(|kernels| kernels.writes_descriptors = true);
    for count in [1, 101, 201] {
        let note = format!(
            "NOTE: {count} descriptors have changed after their launch, in these words: 7\n"
        );
        passed_with(&result, &note);
    }
    let values = "NOTE: first in launch 1: word 7 was 0x00000000, now 0x00000040\n";
    has(&result.0, values);
    // Each word with its values only once.
    assert_eq!(text(&result.0).matches("NOTE: first in").count(), 1);

    // Those that a review named (the counter, the queue, the free slots, more of
    // the bank), and words that we leave at 0.
    let cases = [
        (1, 4, 1 << 14),
        (1, 5, 1),
        (1, 5, 0xfc00_0000),
        (1, 20, 1 << 24),
        (1, 33, 1 << 18),
        (60, 12, 1),
        (60, 63, 1),
        (201, 48, u32::MAX),
    ];
    let numbers: Vec<_> = (0..cases.len()).collect();
    each_of(&numbers, |number| {
        let (launch, word, bits) = cases[number];
        let result = fault(launch, Fault::Descriptor(word, bits));
        passed_with(
            &result,
            &format!(
                "NOTE: 1 descriptors have changed after their launch, in these words: {word}\n"
            ),
        );
        let all = text(&result.0);
        let start = format!("NOTE: first in launch {launch}: word {word} was 0x");
        let line = all.lines().find(|line| line.starts_with(&start));
        let line = line.unwrap_or_else(|| panic!("{all}"));
        let value = |at: usize| u32::from_str_radix(&line[at..at + 8], 16).unwrap();
        let (was, now) = (value(start.len()), value(line.len() - 8));
        assert_eq!(was ^ now, bits, "{line}");
    });
}

#[test]
fn a_clock_that_stands_still_is_only_told() {
    let result = fault(60, Fault::NoClock);
    passed_with(&result, ". NOTE: it does not rise from each to the next");
}

/// The gate is asked before each doorbell.
#[test]
fn the_gate_closes_between_two_launches() {
    let (good, _) = go(|_| {});
    for (launch, part) in [(1, FIRST), (57, MANY), (102, LONG), (150, LONG)] {
        // Its last doorbell before that is the one of the launch before.
        let time = if launch == 1 {
            doorbell(&good, launch) - 150
        } else {
            doorbell(&good, launch - 1) + 20
        };
        let result = go(|board| board.refuse_at = Some((time, Reason::TooHot)));
        failed(
            &result,
            &format!("{part}no new work is accepted: the chip is too hot"),
        );
        let bells = step_8(&result.0).iter().filter(|e| **e == DOORBELL).count();
        assert_eq!(bells, launch - 1);
        has(
            &result.0,
            &format!("the last launch is number {launch} of 201. "),
        );
        has(&result.0, "its doorbell was not rung, ");
        has(&result.0, "stopped after ");
        has_not(&result.0, "NOT stopped");
        // And when all work must stop.
        let result = go(|board| board.stop_at = Some((time, Reason::TooHot)));
        // The words after the first 101 are still of their part.
        let part = if launch == 102 { MANY } else { part };
        failed(&result, &format!("{part}told to stop: the chip is too hot"));
    }
    let time = doorbell(&good, 201) + 40_000;
    let result = go(|board| board.stop_at = Some((time, Reason::FanStopped)));
    assert_eq!(result.1, Err(UNKNOWN));
    has_not(&result.0, "its doorbell was not rung");
    // While one runs.
    let time = doorbell(&good, 57) + 20_000;
    let result = go(|board| {
        board.stop_at = Some((time, Reason::TooHot));
        board.chip.borrow_mut().at_step_7 = Some(Box::new(|chip: &mut Chip| {
            let kernels = &mut chip.copy.as_mut().unwrap().kernels;
            kernels.faults = vec![(56, Fault::NeverEnds)];
        }));
    });
    failed(&result, &format!("{MANY}told to stop: the chip is too hot"));
    has(&result.0, "it was still under way when the step ended for");
}

#[test]
fn step_8_has_a_limit_of_its_own() {
    let (good, _) = go(|_| {});
    let from = doorbell(&good, 1);
    let result = go(|board| {
        board.boundary_takes = 40_000;
        board.boundary_slow_from = from;
    });
    has(&result.0, "it took longer than 30000 ms");
    assert_eq!(result.1, Err(UNKNOWN));
    // What step 7 took does not count.
    let slow = with(|chip| {
        chip.engine.as_mut().unwrap().bind.after = 1_900_000;
        chip.engine.as_mut().unwrap().save.after = 1_900_000;
        chip.copy.as_mut().unwrap().marks = [(900_000, 0), (900_000, 0)];
    });
    passed(&slow);
}

/// Long launches: the PMU and the temperature get their turns in each wait.
#[test]
fn slow_kernels_are_waited_for() {
    let result = kernels(|kernels| {
        kernels.add_takes = 150_000;
        kernels.rounds_take = 90_000;
    });
    passed(&result);
    // It takes so long, so it does less.
    has(&result.0, "write_last did 1000 rounds in at most 90");
    has(&result.0, "the last write_last did 22");
}

const NOT_LONG: &str = "NOTE: in the mean they took less than 5000 us longer than the fastest";

/// As fast as the wait counts in our real code say: 1000 rounds in 9 us, far less
/// than the time between two looks. The long launches must be long all the same.
#[test]
fn fast_kernels_become_long_ones() {
    let change = |fault: Option<(usize, Fault)>| {
        kernels(move |kernels| {
            kernels.rounds_take = 9;
            kernels.faults = fault.into_iter().collect();
        })
    };
    let result = change(None);
    passed(&result);
    has_not(&result.0, "NOTE");
    let chip = result.0.chip.borrow();
    let launches = &chip.copy.as_ref().unwrap().kernels.launches;
    let times: Vec<u32> = launches[102..].iter().map(|l| l.2 / 1000 * 9).collect();
    assert!(times[0] > 1000 && times[3] > 19_000, "{times:?}");
    assert!(times.iter().all(|time| *time <= 20_000), "{times:?}");
    let long = times.iter().filter(|time| **time > 19_000).count();
    assert!(long >= 96, "{times:?}");
    drop(chip);

    // A report that comes before the kernel's end is noticed, and the text says
    // so, although the kernel still runs long after the first look.
    let launches = [103, 104, 105, 150, 201];
    each_of(&launches, |launch| {
        let result = change(Some((launch, Fault::Early)).map(|(l, f)| (l - 1, f)));
        failed(
            &result,
            &format!(
                "{LONG}launch {launch}: the kernel ended after its report: at the first look \
                 number 0 was not there"
            ),
        );
    });
}

/// All reports come too early, so the pace is far too high. The longest kernel
/// ends before the last look.
#[test]
fn reports_that_are_always_early_are_noticed() {
    let result = kernels(|kernels| {
        kernels.rounds_take = 9;
        kernels.faults = (101..201).map(|launch| (launch, Fault::Early)).collect();
    });
    let early = "the kernel ended after its report: at the first look number 0 was not there";
    failed(&result, &format!("{LONG}launch 103: {early}"));
}

/// A kernel that is short all the same is no failure, and it is told what that
/// means.
#[test]
fn long_launches_that_are_short_are_told() {
    passed_with(&kernels(|kernels| kernels.rounds_take = 0), NOT_LONG);
    has_not(&go(|_| {}).0, NOT_LONG);
}

/// A second failure while the results are looked at again: the results came
/// first.
#[test]
fn wrong_results_stay_the_reason() {
    let (good, _) = go(|_| {});
    let time = doorbell(&good, 57) + 40_000;
    let result = go(|board| {
        board.stop_at = Some((time, Reason::TooHot));
        board.chip.borrow_mut().at_step_7 = Some(Box::new(|chip: &mut Chip| {
            let kernels = &mut chip.copy.as_mut().unwrap().kernels;
            kernels.faults = vec![(56, Fault::Nothing)];
        }));
    });
    failed(
        &result,
        &format!("{MANY}launch 57: its mark is there, and no result."),
    );
    has(&result.0, "NOTE: no more looks at them: told to stop");
}

fn read_in_step_8(board: &Orin) -> Vec<u32> {
    let mut all: Vec<_> = step_8(board)
        .iter()
        .filter_map(|event| match event {
            Read(offset) if !of_pmu(*offset) => Some(*offset),
            _ => None,
        })
        .collect();
    all.sort_unstable();
    all.dedup();
    all
}

/// Without an answer of these from the first launch on there is no pass: the
/// flushes, the engine's state and events, and what the stop needs. Any other
/// register may be silent.
#[test]
fn only_these_registers_must_answer() {
    let must = [
        0x7_0000,
        0x7_0010,
        0x40_0100,
        0x40_9100,
        0x40_9c18,
        0x41_a100,
        L0 + 0x8c,
        L0 + 0x200,
        C0,
        P0 + 0x15c,
    ];
    let (good, _) = go(|_| {});
    let all = read_in_step_8(&good);
    assert!(must.iter().all(|o| all.contains(o)), "{all:x?}");
    let is_needed = |o: &u32| must.contains(o) || FENCES.contains(o) || FLAGS.contains(o);
    let may_be_silent = all.iter().filter(|o| !is_needed(o)).count();
    assert_eq!(may_be_silent, 30, "{all:x?}");
    each_of(&all, |offset| {
        let result = kernels(move |kernels| kernels.silent = vec![offset]);
        if !is_needed(&offset) {
            return passed_with(&result, &format!("at {offset:#08x} does not answer"));
        }
        assert!(result.1.is_err(), "{offset:#x}");
        let all = text(&result.0);
        let at = all.find("Step 8 has failed").unwrap();
        let why = all[at..].lines().next().unwrap();
        let is_flag = FENCES.contains(&offset) || FLAGS.contains(&offset);
        assert!(
            is_flag || why.contains(&format!("{offset:#08x}")) || why.contains("unreadable"),
            "{why}"
        );
    });
}

/// A read that gives an error answer once, which leaves its flag. Every
/// register has one in each of these runs, each time at another place between
/// its first read and its last one. The PMU's registers may end the step with
/// their name, so each of them has its own run. So have the fences, and the flags,
/// which are read once more after any other error answer.
#[test]
fn one_error_answer_ends_nothing_without_a_name() {
    const RUNS: usize = 24;
    let (good, _) = go(|_| {});
    let mut counts = BTreeMap::new();
    for event in step_8(&good) {
        if let Read(offset) = event {
            *counts.entry(offset).or_insert(0_usize) += 1;
        }
    }
    let is_alone = |o: &u32| FLAGS.contains(o) || FENCES.contains(o) || of_pmu(*o);
    let (alone, others): (Vec<_>, Vec<_>) = counts.into_iter().partition(|(o, _)| is_alone(o));
    assert!(
        alone.len() < 20 && others.len() > 35,
        "{alone:x?} {others:x?}"
    );
    // The first read, the last one, and between them.
    let turn = |count: usize, run: usize, runs: usize| (count - 1) * run / (runs - 1);
    let mut runs: Vec<Vec<(u32, usize)>> = Vec::new();
    for run in 0..RUNS {
        let all = others
            .iter()
            .map(|(o, count)| (*o, turn(*count, run, RUNS)));
        runs.push(all.collect());
    }
    for run in 0..3 {
        runs.extend(
            alone
                .iter()
                .map(|(o, count)| vec![(*o, turn(*count, run, 3))]),
        );
    }
    let numbers: Vec<usize> = (0..runs.len()).collect();
    each_of(&numbers, |number| {
        let turns = runs[number].clone();
        let result = go(|board| board.chip.borrow_mut().bad_turns = turns);
        let (offset, _) = runs[number][0];
        if number < RUNS || result.1.is_ok() {
            let left = result.0.chip.borrow().bad_turns.clone();
            // The answers change the times, and so the number of looks: in the
            // run with the last reads a few of these may not come.
            let is_last = number == RUNS - 1 && left.iter().all(|(_, reads)| *reads < 3);
            assert!(left.is_empty() || is_last, "{number}: {left:x?}");
            return passed(&result);
        }
        let all = text(&result.0);
        assert!(
            all.contains(&format!("{offset:#08x}")) || FENCES.contains(&offset),
            "{all}"
        );
    });
}

/// The flags are read more often than all else. One error answer of each, alone,
/// at many places: it is told by name and ends nothing.
#[test]
fn one_error_answer_of_a_flag_is_only_told() {
    let (good, _) = go(|_| {});
    let events = step_8(&good);
    let mut runs = Vec::new();
    for offset in FLAGS {
        let count = events.iter().filter(|e| **e == Read(offset)).count();
        assert!(count > 2000, "{offset:#x}: {count}");
        // The first ones and the last ones, and some between.
        runs.extend((0..8).map(|at| (offset, at)));
        runs.extend((1..9).map(|part| (offset, count * part / 9)));
    }
    let numbers: Vec<usize> = (0..runs.len()).collect();
    each_of(&numbers, |number| {
        let (offset, turn) = runs[number];
        let result = go(|board| board.chip.borrow_mut().bad_turns = vec![(offset, turn)]);
        assert!(result.0.chip.borrow().bad_turns.is_empty());
        passed(&result);
        has(&result.0, &format!("at {offset:#08x} gave "));
    });
}

#[test]
fn step_8_may_touch_only_the_list_of_step_7() {
    let covered = |offset: u32, write: bool| {
        regs::STEP_7.iter().any(|register| {
            let rows = (0..).map_while(|i| register.row(i));
            let mut rows = rows.filter(|row| !write || !matches!(row.allowed(), regs::Use::Read));
            rows.any(|row| row.offset() == offset)
        })
    };
    for result in [
        go(|_| {}),
        fault(57, Fault::NeverEnds),
        fault(1, Fault::Nothing),
    ] {
        for event in step_8(&result.0) {
            match event {
                Read(offset) => assert!(covered(offset, false), "{offset:#x}"),
                Wrote(offset, _) => assert!(covered(offset, true), "{offset:#x}"),
                Announced(_) | Said(_) => {}
                _ => {}
            }
        }
    }
}

/// The numbers of the CPU, against a loop and against what the plan wants of
/// them.
#[test]
fn the_cpu_knows_what_must_come() {
    let step = |x: u32| x.wrapping_mul(0x9e37_79b1).wrapping_add(1);
    let mut slow: Vec<u32> = (0..NUMBERS as u32).collect();
    for rounds in 0..=1000 {
        let right = Right::of(Task::Last { rounds });
        if rounds < 40 || rounds > 990 {
            assert!(slow.iter().enumerate().all(|(i, x)| right.number(i) == *x));
        }
        slow.iter_mut().for_each(|x| *x = step(*x));
    }
    let far = Right::of(Task::Last { rounds: 123_456 });
    let slow = (0..123_456).fold(77, |x, _| step(x));
    assert_eq!(far.number(77), slow);

    let mut rounded = 0;
    for from in 0..=100 {
        let right = Right::of(Task::Add { from });
        for at in 0..NUMBERS {
            let (a, b) = (a(from + at), b(at));
            let sum = f32::from_bits(right.number(at));
            assert!(a.is_normal() && b.is_normal() && sum.is_normal());
            assert_eq!(sum.to_bits(), (a + b).to_bits());
            assert!((0.0039..256.0).contains(&a.abs()) && (0.0039..256.0).contains(&b.abs()));
            rounded += usize::from(f64::from(a) + f64::from(b) != f64::from(sum));
            // Nor is it what another launch has left there.
            for other in [from + 1, from + 8, from + 100] {
                if other <= 100 {
                    let other = Right::of(Task::Add { from: other });
                    assert_ne!(other.number(at), right.number(at));
                }
            }
        }
    }
    assert!(rounded > 101 * NUMBERS / 2, "{rounded}");
}

/// About 20 ms, never far above 100, and never slower than what was seen.
#[test]
fn the_pace_is_that_of_the_fastest_launch() {
    let next = |took| Pace::of(1000, took).next();
    assert_eq!(next(200), 100_000);
    assert_eq!([next(0), next(1)], [11_000_000; 2]);
    assert_eq!([next(900_000), next(u64::MAX)], [22, 1]);
    let mut pace = Pace::of(1000, 27_106);
    // Another line on serial, which says nothing new.
    pace.learn(738, 27_100);
    assert_eq!(pace.next(), 737);
    pace.learn(737, 107);
    assert_eq!(pace.next(), 137_757);
    pace.learn(137_757, 1340);
    pace.learn(500, u64::MAX);
    assert_eq!(pace.next(), 2_056_074);
}

/// Results that come while they are compared: what was seen first is told, and
/// not what is there by then.
#[test]
fn a_result_is_judged_and_told_by_one_read() {
    let right = Right::of(Task::Add { from: 0 });
    let reads = core::cell::RefCell::new([0; NUMBERS]);
    let seen = |late: core::ops::Range<usize>| {
        *reads.borrow_mut() = [0; NUMBERS];
        let reads = &reads;
        move |at: usize| {
            reads.borrow_mut()[at] += 1;
            match late.contains(&at) && reads.borrow()[at] == 1 {
                true => !right.number(at),
                false => right.number(at),
            }
        }
    };
    let nine = Wrong::Results(3, 9, !right.number(9), right.number(9));
    for (late, end) in [
        (0..0, Ok(())),
        (9..12, Err(nine)),
        (0..NUMBERS, Err(Wrong::Nothing)),
    ] {
        assert_eq!(judge(seen(late), right), end);
        assert_eq!(*reads.borrow(), [1; NUMBERS]);
    }
}
