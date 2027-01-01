// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step 6 on the simulated board.

use alloc::{format, string::String, vec, vec::Vec};
use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use smallaios_kernel::work_gate::Reason;

use super::acr_tests::files;
use super::channel::{build, Contents, NAMES};
use super::channel_walk::{CheckedChannel, Wrong};
use super::commands::Form;
use super::copy::{parse_choice, Case, Choice};
use super::copy_simulator::{Context, Copy, Place, Reads, C, CE, EVER, L, OURS, P, P2, RESETS};
use super::pmu_simulator::Pmu;
use super::region::tests::{high, lend};
use super::region::{Region, SIZE};
use super::regs;
use super::simulator::Event::{self, Announced, Read, Said, Wrote};
use super::simulator::{Chip, Orin, Treatment, SECOND};
use super::steps::{go_through, run, End};

const STRAY: End = End::SwitchOff("a write outside the GPU's memory");
const UNKNOWN: End = End::SwitchOff("a GPU step failed after it had changed the GPU");
const NOT_WRITTEN: End = End::SwitchOff("a GPU step failed, and what the GPU wrote is not known");
const DOORBELL: Event = Wrote(0xbb_0090, 0x1_0001);

/// An error answer.
const NO: u32 = 0xbadf_5040;

type Result6 = (Orin, Result<bool, End>);

/// Steps 1 to 6 without the watch.
fn go(change: impl FnOnce(&mut Orin)) -> Result6 {
    lend(|region| {
        let mut board = Orin::with_copy(region, files());
        change(&mut board);
        let end = go_through(&mut board, 6).map(|running| running.is_some());
        board.region = None;
        (board, end)
    })
}

fn with(change: impl FnOnce(&mut Chip)) -> Result6 {
    go(|board| change(&mut board.chip.borrow_mut()))
}

fn copy(change: impl FnOnce(&mut Copy)) -> Result6 {
    with(|chip| change(chip.copy.as_mut().unwrap()))
}

fn pmu(change: impl FnOnce(&mut Pmu)) -> Result6 {
    with(|chip| change(chip.pmu.as_mut().unwrap()))
}

fn case(case: Case, change: impl FnOnce(&mut Copy)) -> Result6 {
    go(|board| {
        board.choice.case = case;
        if case == Case::High {
            board.high = Some(high());
        }
        change(board.chip.borrow_mut().copy.as_mut().unwrap());
    })
}

fn text(board: &Orin) -> String {
    let all = board.text();
    all[all.find("GPU step 6: ").expect("no step 6")..].into()
}

fn has(board: &Orin, wanted: &str) {
    let all = text(board);
    assert!(all.contains(wanted), "no '{wanted}' in:\n{all}");
}

fn has_not(board: &Orin, wanted: &str) {
    let all = text(board);
    assert!(!all.contains(wanted), "'{wanted}' in:\n{all}");
}

fn step_6(board: &Orin) -> Vec<Event> {
    let events = board.events();
    let first = |e: &Event| matches!(e, Said(line) if line.starts_with("GPU step 6: "));
    let start = events.iter().position(first).expect("no step 6");
    events[start..].to_vec()
}

fn writes(board: &Orin) -> Vec<(u32, u32)> {
    let events = step_6(board).into_iter();
    events
        .filter_map(|event| match event {
            Wrote(offset, value) => Some((offset, value)),
            _ => None,
        })
        .collect()
}

fn doorbells(board: &Orin) -> usize {
    step_6(board).iter().filter(|e| **e == DOORBELL).count()
}

/// From the first moment of step 6 on, nobody waits longer for the temperature
/// monitor.
fn no_long_gap(board: &Orin) {
    let begins = {
        let chip = board.chip.borrow();
        let access = |e: &&Event| matches!(e, Read(_) | Wrote(..));
        let after = step_6(board).iter().filter(access).count();
        chip.times[chip.times.len() - after]
    };
    let looks = board.boundaries.windows(2).filter(|pair| pair[1] >= begins);
    let longest = looks.map(|pair| pair[1] - pair[0]).max().unwrap();
    assert!(longest < SECOND / 10, "{longest} us:\n{}", text(board));
}

fn passed((board, end): &Result6) {
    assert_eq!(*end, Ok(true), "{}", text(board));
    has(board, "THE COPY WORKS. ");
    has(board, "GPU step 6 of 6 done");
    has_not(board, "FAILED");
    has_not(board, "has failed");
    assert_eq!(doorbells(board), 2);
    let chip = board.chip.borrow();
    assert_eq!(chip.flags, [0; 3]);
    assert_eq!(chip.copy.as_ref().unwrap().submits, [2, 0]);
    assert_eq!(chip.copy.as_ref().unwrap().written_to_stop, []);
    drop(chip);
    no_long_gap(board);
}

fn passed_with(result: &Result6, note: &str) {
    passed(result);
    has(&result.0, note);
}

/// Failed, with this many doorbells before. Whatever it was: a report, no
/// doorbell and no submit after it, and the engine in reset if it knew the
/// channel.
fn failed_with((board, end): &Result6, why: &str, wanted: End, rung: usize) {
    has(board, &format!("Step 6 has failed {why}"));
    let reason = &why[why.find(": ").unwrap() + 2..];
    has(board, &format!("GPU step 6 of 6 FAILED: {reason}"));
    has_not(board, "THE COPY WORKS");
    assert_eq!(*end, Err(wanted), "{}", text(board));
    assert_eq!(doorbells(board), rung, "{}", text(board));
    let all = text(board);
    assert_eq!(all.matches("Step 6 has failed").count(), 1, "{all}");
    let report = &all[all.find("Step 6 has failed").unwrap()..];
    assert!(report.contains("flags left by step 6: ring"));
    assert!(report.contains(">> read memory faults, at 0x100e60"));
    assert!(report.contains("0x10a0f4 PMU state: "));
    let last = all.lines().last().unwrap();
    assert!(last.ends_with("STILL ON appears: CUT THE POWER AT ONCE"));

    let events = step_6(board);
    let is_failure = |e: &Event| matches!(e, Said(line) if line.starts_with("Step 6 has failed"));
    let at = events.iter().position(is_failure).unwrap();
    let submit = |e: &Event| matches!(e, Wrote(o, _) if *o == L + 0x88);
    let known = events[..at].iter().any(|e| *e == Wrote(L + 0x88, 2));
    assert!(!events[at..].iter().any(|e| submit(e) || *e == DOORBELL));
    let stopped = events[at..].iter().any(|e| *e == Wrote(L + 0x98, 0));
    let was_off = events[..at].iter().any(|e| *e == Wrote(L + 0x88, 0));
    // After a stop that went well there is nothing left to stop.
    assert_eq!(stopped, known && !(was_off && why.contains("last looks")));
    if stopped {
        let engines = board.chip.borrow().engines;
        assert_eq!(engines & RESETS, RESETS & !OURS);
    }
    no_long_gap(board);
}

fn failed(result: &Result6, why: &str, rung: usize) {
    failed_with(result, why, UNKNOWN, rung);
}

const LOOK: &str = "while it only looked: ";
const RESET: &str = "with the reset of the copy engines: ";
const SETUP: &str = "with the setup of engine and runlist: ";
const MEMORY: &str = "with the channel's memory: ";
const SUBMIT: &str = "with the submit of the channel: ";
const A: &str = "in stage A, the mark without a copy: ";
const B: &str = "in stage B, the copy: ";
const COMPARE: &str = "with the first look at the copy: ";
const STOP: &str = "with the stop of the channel, after both stages: ";
const LAST: &str = "with the last looks: ";

/// What serves the PMU, which may come in other portions.
pub(super) fn of_pmu(offset: u32) -> bool {
    matches!(offset, 0x10_a000..0x10_c000)
}

/// Everything that step 6 writes, in order. A change here changes what happens
/// on the board.
#[test]
fn a_good_run_writes_exactly_this() {
    let result = go(|_| {});
    passed_with(&result, "Case 1: 65536 bytes are right");
    let board = result.0;
    let writes: Vec<_> = writes(&board)
        .into_iter()
        .filter(|(offset, _)| !of_pmu(*offset))
        .collect();
    let value = |offset| writes.iter().find(|(o, _)| *o == offset).unwrap().1;
    let roots: Vec<_> = writes.iter().filter(|(o, _)| *o == 0x10_0cb8).collect();
    // Two sets of five pages, then BAR2's block behind the instance block, two
    // pages, and the runlist.
    let root = roots[0].1 >> 4;
    let runlist = u64::from(root + 13) << 12;
    let wanted = [
        (0x600, 0x1000),
        (0x600, 0x103c),
        (CE + 0x14, 8),
        (L + 0x300, 0x8000_07ff),
        (L + 0x28, 0x64),
        (P + 0x108, 0x0100_0000),
        // Bit 16 still shows the event that was just cleared.
        (L + 0x100, 0x1_0330),
        (0x7_0000, 1),
        (0x10_0cb8, root << 4 | 2),
        (0x10_0cbc, 0x8000_0001),
        (0x10_0cb8, (root + 5) << 4 | 2),
        (0x10_0cbc, 0x8000_0001),
        (0x1714, 0xb000_0000 | (root + 11)),
        (L + 0x80, runlist as u32 | 3),
        (L + 0x84, (runlist >> 32) as u32),
        (L + 0x88, 2),
        (C, 2),
        (0xbb_0090, 0x1_0001),
        (0xbb_0090, 0x1_0001),
        (C, 3),
        (L + 0x98, 0x0100_0001),
        (C, 0xffff_ffff),
        (L + 0x88, 0),
        (0x7_0000, 1),
        (0x7_0010, 1),
        (0x7_0000, 1),
    ];
    assert_eq!(writes, wanted);
    assert_eq!(value(0x1714) >> 28, 0xb);
}

/// Then comes the watch of step 5, and the request to cut the power.
#[test]
fn after_a_pass_the_gpu_is_watched() {
    let (board, end) = lend(|region| {
        let mut board = Orin::with_copy(region, files());
        let end = run(&mut board, 6);
        board.region = None;
        (board, end)
    });
    assert_eq!(end, End::CutThePower, "{}", text(&board));
    has(
        &board,
        "GPU step 6 of 6 done\nNow the GPU is watched for 120 s",
    );
    has(
        &board,
        "watched for 120 of 120 s: guard bands and the 4 MiB",
    );
    no_long_gap(&board);
}

/// With a limit of 5 nothing of step 6 is there, not even with its files.
#[test]
fn a_limit_of_5_does_not_touch_the_host() {
    let run_5 = |with_copy: bool| {
        lend(|region| {
            let mut board = Orin::with_copy(region, files());
            if with_copy {
                board.choice.case = Case::High;
                board.choice.form = Form::OwnMark;
            } else {
                board.chip.borrow_mut().copy = None;
            }
            assert!(go_through(&mut board, 5).unwrap().is_some());
            board.region = None;
            board
        })
    };
    let [with, without] = [true, false].map(run_5);
    assert_eq!(with.deeds().len(), without.deeds().len());
    assert!(!with.text().contains("step 6"));
    for event in with.deeds() {
        if let Read(offset) | Wrote(offset, _) = event {
            let of_host = matches!(offset, 0x4_0000..0x4_3000 | 0xbb_0000..0xc3_0000);
            assert!(!of_host, "{offset:#x}");
        }
    }
}

#[test]
fn the_other_launch_form() {
    let own = |board: &mut Orin| board.choice.form = Form::OwnMark;
    let result = go(own);
    passed_with(
        &result,
        "launch form 2, EwokOS's, the engine leaves the mark",
    );
    // Its mark is the engine's, so it can come before the host's would.
    let result = go(|board| {
        own(board);
        board.chip.borrow_mut().copy.as_mut().unwrap().marks[1].0 = EVER;
    });
    failed(&result, &format!("{B}mark B did not come in 1000 ms"), 2);
}

#[test]
fn case_2_says_whether_cleaning_is_needed() {
    let dirty = |reads| case(Case::NotCleaned, |copy| copy.reads = reads);
    let result = dirty(Reads::Memory);
    passed_with(
        &result,
        "Case 2: the GPU reads memory and not the CPU's caches",
    );
    passed_with(&dirty(Reads::Caches([true; 2])), "Case 2: NOT DECIDED. ");
    passed_with(
        &dirty(Reads::Caches([true, false])),
        "Case 2: 512 of 1024 lines had left the caches in time",
    );
    // Neither the one nor the other.
    let result = case(Case::NotCleaned, |copy| {
        copy.strays = vec![(1, 600, Place::Target, 0x1_0040, 1)];
    });
    failed(
        &result,
        &format!("{COMPARE}the copy is wrong: a line of 64 bytes at"),
        2,
    );
    let result = case(Case::NotCleaned, |copy| copy.copied.0 = EVER);
    failed(&result, &format!("{COMPARE}the copy is wrong"), 2);
    has(&result.0, "the target: not one byte was copied");
}

/// Between the CPU's writes to the source and the doorbell: no line, which
/// would take long, and nothing else that could empty the caches.
#[test]
fn case_2_loses_no_time_before_the_doorbell() {
    let result = case(Case::NotCleaned, |_| {});
    passed(&result);
    let events = step_6(&result.0);
    let rung: Vec<_> = (0..events.len())
        .filter(|at| events[*at] == DOORBELL)
        .collect();
    let line = events[..rung[1]]
        .iter()
        .rposition(|e| matches!(e, Announced(line) if line.contains("Stage B")))
        .unwrap();
    let between = &events[line + 1..rung[1]];
    let cleaned = between.iter().filter(|e| matches!(e, Event::Cleaned(..)));
    // The line of the ring's end, before and after.
    assert_eq!(cleaned.clone().count(), 2);
    assert!(cleaned.clone().all(|e| matches!(e, Event::Cleaned(_, 64))));
    assert!(!between.iter().any(|e| matches!(e, Said(_) | Announced(_))));
}

#[test]
fn case_3_reads_high_memory() {
    let result = case(Case::High, |_| {});
    passed_with(&result, "Case 3: high memory works, the GPU reads above");
    // Address bits that are cut off.
    let result = case(Case::High, |copy| copy.reads = Reads::Cut(34));
    failed(
        &result,
        &format!("{COMPARE}the copy is wrong: a byte at"),
        2,
    );
    has(&result.0, "the target begins with 00005555 ");
    // Nothing that would be there without high memory.
    let result = go(|board| board.choice.case = Case::High);
    failed(
        &result,
        &format!("{MEMORY}the channel cannot be made: there is no high memory for its source"),
        0,
    );
    // Its guards are looked at like the region's.
    let mut guard = 0;
    let result = go(|board| {
        board.choice.case = Case::High;
        let high = high();
        guard = high.span().1 - 5;
        board.high = Some(high);
        let mut chip = board.chip.borrow_mut();
        chip.copy.as_mut().unwrap().strays = vec![(1, 700, Place::Memory(guard), 0, 4)];
    });
    let why = format!("{LAST}a guard band has changed, first at {guard:#x}");
    failed_with(&result, &why, STRAY, 2);
}

/// A value of a register that does not fit ends the step before its first
/// write.
#[test]
fn what_does_not_fit_ends_it_before_the_first_write() {
    for (offset, value, why) in [
        (0x2_24fc, 0x0010_0003, "the device table's size register"),
        (
            0x600,
            0x4000_0002,
            "the graphics engine is not out of reset",
        ),
        (
            L + 0x04,
            0xc2_200a,
            "that is not what we have registers for",
        ),
        // The graphics engine's table, and one that is none.
        (
            L + 0x04,
            0xc2_000b,
            "that is not what we have registers for",
        ),
        (
            L + 0x04,
            0xc2_210b,
            "that is not what we have registers for",
        ),
        (
            L + 0x04,
            0xca_000b,
            "that is not what we have registers for",
        ),
        (L + 0x04, 0xbadf_5040, "runlist's channel table at 0xc00404"),
        (
            L + 0x08,
            0x80_0000,
            "that is not what we have registers for",
        ),
        (L + 0x08, 0xffff_ffff, "does not answer"),
        (
            L + 0x10,
            0x0004_1002,
            "that is not what we have registers for",
        ),
        (
            L + 0x10,
            0x8004_1003,
            "that is not what we have registers for",
        ),
        (
            L + 0x10,
            0x8004_3006,
            "that is not what we have registers for",
        ),
        (L + 0x10, 0xbad0_0100, "does not answer"),
        (L + 0x8c, 0x8002, "a submit is still under way"),
        (L + 0x8c, 0xbadf_1100, "does not answer"),
        (L + 0x94, 1, "the runlist is off"),
        (L + 0x200, 0x2003, "its engine is not empty"),
        (C, 0x2, "the channel is in use already"),
        (C, 0x40, "the channel is in use already"),
        (P + 0x15c, 0xe000, "its PBDMA is not empty"),
        (P + 0x15c, 0xbadf_1100, "does not answer"),
    ] {
        let result = copy(|copy| copy.values = vec![(offset, value)]);
        failed(&result, LOOK, 0);
        has(&result.0, why);
        let writes = writes(&result.0);
        let ours = |(offset, _): &&(u32, u32)| !of_pmu(*offset) && *offset != 0x1100;
        assert_eq!(writes.iter().find(ours), None, "{offset:#x} {value:#x}");
    }
}

/// Changes to the rows, and what the step says.
#[test]
fn the_choice_of_the_engine() {
    let devices = |change: &dyn Fn(&mut Vec<u32>)| {
        with(|chip| {
            change(&mut chip.devices);
            chip.copy.as_mut().unwrap().values = vec![(0xc0_0804, NO)];
        })
    };
    // Row 12: engine 2. Its three rows, and those of engine 3.
    let result = devices(&|rows| rows[14] = 0x00c0_0401);
    // Engine 2 is not the first of its runlist, so it is engine 3, for which
    // this board has no answers.
    has(
        &result.0,
        "taken: copy engine 3, reset number 5, runlist at 0xc00800",
    );
    type Change<'a> = &'a dyn Fn(&mut Vec<u32>);
    let none = "no copy engine that this step can use: ";
    let cases: [(Change, String); 9] = [
        (
            &|rows| {
                rows[12] = 0x9300_0011;
                rows[15] = 0x9301_0011;
            },
            format!("{none}none has a runlist"),
        ),
        // Both on the graphics engine's runlist.
        (
            &|rows| {
                rows[14] = 0x00c0_0000;
                rows[17] = 0x00c0_0000;
            },
            format!("{none}none has a runlist"),
        ),
        // One of them on that of graphics engine 1.
        (
            &|rows| {
                rows[14] = 0x00c0_0c00;
                rows[17] = 0x00c0_0000;
            },
            format!("{none}none has a runlist"),
        ),
        // Both on the same one.
        (
            &|rows| rows[17] = 0x00c0_0400,
            format!("{none}none has a runlist"),
        ),
        // One we have no registers for.
        (
            &|rows| {
                rows[14] = 0x00c0_1000;
                rows[17] = 0x00c0_1400;
            },
            format!("{none}none has a runlist"),
        ),
        // Rows that are no engine's.
        (
            &|rows| {
                rows[13] = 0x8010_4004;
                rows[16] = 0x8010_4005;
            },
            format!("{none}none has a runlist"),
        ),
        // The reset of the graphics engine, and that of graphics engine 1.
        (
            &|rows| rows[13] = 0xc010_400c,
            format!("{none}one of them has a reset number that cannot be right"),
        ),
        (
            &|rows| rows[13] = 0xc010_4001,
            format!("{none}one of them has a reset number that cannot be right"),
        ),
        (
            &|rows| rows[16] = 0xc010_4020,
            format!("{none}one of them has a reset number that cannot be right"),
        ),
    ];
    for (change, why) in cases {
        let (board, end) = devices(change);
        assert!(board.text().contains(&why), "{why}:\n{}", board.text());
        assert_eq!(end, Err(UNKNOWN));
        assert!(!board.text().contains("0x000600: all copy engines"));
    }
    // Engine 2 alone, and a count that does not fit.
    let result = copy(|copy| copy.values = vec![(0x2_2444, 0xffe3)]);
    passed_with(
        &result,
        "NOTE: the GPU says it has 3 copy engines, and its table has 4",
    );
}

#[test]
fn the_engines_after_their_reset() {
    let result = copy(|copy| copy.engines_late = u32::MAX);
    failed(
        &result,
        &format!("{RESET}engine enables at 0x000600 did not get there in time"),
        0,
    );
    let result = copy(|copy| copy.engines_stuck = 1 << 3);
    failed(&result, &format!("{RESET}engine enables at 0x000600"), 0);
    let engine = |offset, value| copy(|copy| copy.values = vec![(offset, value)]);
    for value in [0, 0x3ff] {
        failed(
            &engine(0x10_4028, value),
            &format!("{SETUP}parts of the copy engines at 0x104028 reads {value:#x}"),
            0,
        );
    }
    passed(&engine(0x10_4028, 0x1ff));
    failed(
        &engine(CE + 0x04, 0x8000_0001),
        &format!("{SETUP}0x104504 copy engine bound: 0x80000001: it belongs to a channel"),
        0,
    );
    failed(
        &engine(CE + 0x10, 4),
        &format!("{SETUP}0x104510 copy engine events: 0x00000004, launch error: it has events"),
        0,
    );
    // The barriers are there already.
    let result = engine(CE + 0x14, 0x19);
    passed(&result);
    assert!(!writes(&result.0).iter().any(|(o, _)| *o == CE + 0x14));
}

/// Whatever only tells more may be silent. Each is asked once.
#[test]
fn registers_that_never_answer_change_nothing() {
    let diagnostic = [
        0x2_2444,
        0x10_4028,
        CE + 0x04,
        CE + 0x10,
        CE + 0x14,
        L,
        L + 0x14,
        L + 0x108,
        L + 0x50,
        L + 0x54,
        L + 0x220,
        0x10_0e60,
        0x10_0e5c,
    ];
    for silent in diagnostic {
        let result = copy(|copy| copy.values = vec![(silent, NO)]);
        passed_with(
            &result,
            &format!("at {silent:#08x} does not answer, it reads 0xbadf5040. Not asked again"),
        );
        let asked = step_6(&result.0);
        let asked = asked.iter().filter(|e| **e == Read(silent));
        assert_eq!(asked.count(), 1, "{silent:#x}");
    }
    let all = copy(|copy| copy.values = diagnostic.map(|o| (o, NO)).to_vec());
    passed(&all);
    // Nor in a report.
    let all = copy(|copy| {
        copy.values = diagnostic.map(|o| (o, NO)).to_vec();
        copy.marks[0].0 = EVER;
    });
    failed(&all, &format!("{A}mark A did not come"), 1);
    let asked = step_6(&all.0);
    for silent in diagnostic {
        let asked = asked.iter().filter(|e| **e == Read(silent));
        assert_eq!(asked.count(), 1, "{silent:#x}");
    }
}

/// Many runs, several at a time.
pub(super) fn each_of<T: core::marker::Copy + Sync>(all: &[T], look: impl Fn(T) + Sync) {
    extern crate std;
    // One test after the other: each thread takes much of the address space.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get().min(12)) {
            scope.spawn(|| {
                while let Some(one) = all.get(next.fetch_add(1, Relaxed)) {
                    look(*one);
                }
            });
        }
    });
}

/// The registers that step 6 reads in a good run, but for those of the PMU.
fn read_in_step_6(board: &Orin) -> Vec<u32> {
    let mut all: Vec<_> = step_6(board)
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

/// The rows of the device table: what they say decides everything.
pub(super) fn of_table(offset: u32) -> bool {
    offset == 0x2_24fc || matches!(offset, 0x2_2800..0x2_3000)
}

/// The two that every look at the error flags begins with. Their values mean
/// nothing, so they are not judged, but the flag stays and ends the step.
pub(super) const FENCES: [u32; 2] = [0x12_21fc, 0x12_41fc];
/// The error flags themselves.
pub(super) const FLAGS: [u32; 3] = [0x12_0058, 0x12_005c, 0x1100];

/// Without an answer of these for good there is no pass. Any other register may
/// be silent, whether or not it takes what is written to it.
#[test]
fn only_these_registers_must_answer() {
    let must = [
        // The switch of the engines.
        0x600,
        // Runlist: its table, doorbell, PBDMA, address, state, whether it is
        // off, and its engine.
        L + 0x04,
        L + 0x08,
        L + 0x10,
        L + 0x80,
        L + 0x84,
        L + 0x8c,
        L + 0x94,
        L + 0x200,
        // The channel, and what is on the PBDMA.
        C,
        P + 0x15c,
        // Whether old page tables are forgotten, whether BAR2 is ready, and
        // whether the GPU's cache is written out.
        0x10_0c80,
        0x1710,
        0x7_0000,
        0x7_0010,
    ];
    let (good, _) = go(|_| {});
    let all = read_in_step_6(&good);
    let is_needed =
        |o: &u32| of_table(*o) || must.contains(o) || FENCES.contains(o) || FLAGS.contains(o);
    assert!(must.iter().all(|o| all.contains(o)));
    let may_be_silent = all.iter().filter(|o| !is_needed(o)).count();
    assert_eq!(may_be_silent, 21, "{all:x?}");
    let both: Vec<_> = all.iter().flat_map(|o| [(*o, false), (*o, true)]).collect();
    each_of(&both, |(offset, refuses)| {
        let result = copy(|copy| {
            copy.values = vec![(offset, NO)];
            if refuses {
                copy.refuse = vec![offset];
            }
        });
        if !is_needed(&offset) {
            passed_with(&result, &format!("at {offset:#08x} does not answer"));
            return;
        }
        assert!(result.1.is_err(), "{offset:#x}");
        let all = text(&result.0);
        let at = all.find("Step 6 has failed").unwrap();
        let why = all[at..].lines().next().unwrap();
        let named = why.contains(&format!("at {offset:#08x}"));
        assert!(FENCES.contains(&offset) || named, "{why}");
    });
}

/// What was written cannot be read back: that is told, and proves nothing.
#[test]
fn a_register_that_falls_silent_ends_nothing() {
    for offset in [CE + 0x14, L + 0x300, L + 0x28, P + 0x108, L + 0x100, 0x1714] {
        let result = copy(|copy| copy.mute = vec![offset]);
        passed_with(&result, &format!("at {offset:#08x} does not answer"));
    }
    // Of the runlist's address the GPU makes use, so it must be right.
    for offset in [L + 0x80, L + 0x84] {
        let result = copy(|copy| copy.mute = vec![offset]);
        failed(&result, &format!("{SUBMIT}runlist's address"), 0);
    }
}

/// Every read of the step gives an error answer once, which leaves an error
/// flag. Before the first change that may end the step, with the register's
/// name. After it, only where nothing can be done without the answer.
#[test]
fn one_error_answer_ends_nothing_without_a_name() {
    let (good, _) = go(|_| {});
    let before = {
        let all = good.events();
        let reads = |events: &[Event]| events.iter().filter(|e| matches!(e, Read(_))).count();
        reads(&all) - reads(&step_6(&good))
    };
    let reads: Vec<_> = step_6(&good)
        .iter()
        .filter_map(|event| match event {
            Read(offset) => Some(*offset),
            _ => None,
        })
        .collect();
    let first_change = {
        let events = step_6(&good);
        let at = events.iter().position(|e| matches!(e, Wrote(0x600, _)));
        let earlier = &events[..at.unwrap()];
        earlier.iter().filter(|e| matches!(e, Read(_))).count()
    };
    // After the first change: the switch of the engines, the runlist's address,
    // and the flush of the GPU's cache.
    let once = [0x600, L + 0x80, L + 0x84, 0x7_0000, 0x7_0010];
    let later = AtomicUsize::new(0);
    let numbered: Vec<_> = reads.iter().copied().enumerate().collect();
    each_of(&numbered, |(i, offset)| {
        let result = with(|chip| {
            chip.bad_read = Some((before + i + 1, NO));
            chip.bad_read_is_noted = true;
        });
        let events = step_6(&result.0);
        let same = events.iter().filter(|e| matches!(e, Read(_))).nth(i);
        assert_eq!(same, Some(&Read(offset)));
        if result.1.is_ok() {
            passed(&result);
            later.fetch_add(usize::from(i > first_change), Relaxed);
            return;
        }
        if FENCES.contains(&offset) {
            return;
        }
        let all = text(&result.0);
        let named = format!("at {offset:#08x} does not answer");
        assert!(all.contains(&named), "{all}");
        let may_end = i <= first_change || once.contains(&offset) || FLAGS.contains(&offset);
        assert!(may_end, "read {i}, {offset:#x}:\n{all}");
    });
    assert!(later.into_inner() > 100);
}

/// What was there on the second PBDMA before is none of our business, and we
/// cannot clear it.
#[test]
fn events_of_the_second_pbdma_are_only_told() {
    let note = "NOTE: events of the second PBDMA, which gets nothing of ours: 0xc00500 runlist \
                events: 0x00020000, events of the second PBDMA";
    // Our board's copy engine has only one, so this is another board.
    let second = (L + 0x14, 0x8004_1803);
    let result = copy(|copy| {
        copy.values = vec![second];
        copy.raise(P2 + 0x108, 1 << 24);
    });
    passed_with(&result, note);
    has(
        &result.0,
        "0x041908 PBDMA events 0: 0x01000000, the engine is in",
    );
    assert_eq!(
        text(&result.0)
            .matches("NOTE: events of the second")
            .count(),
        1
    );
    // Nor does one that comes meanwhile.
    for stage in [0, 1] {
        let result = copy(|copy| {
            copy.values = vec![second];
            copy.events = vec![(stage, 50, P2 + 0x148, 1 << 3)];
        });
        passed_with(&result, note);
    }
    // Our own shows there, too.
    let result = copy(|copy| copy.events = vec![(0, 50, L + 0x100, 1 << 18)]);
    failed(&result, &format!("{A}the GPU reports a fault: 0xc00500"), 1);
}

/// Bits that the chip works out itself may lag behind, for a while.
#[test]
fn a_status_may_need_a_moment() {
    for lag in [0, 1, 900] {
        let result = copy(|copy| {
            copy.lag = lag;
            copy.raise(C, 0x10);
        });
        passed(&result);
    }
    // But not for ever. The lines on serial take a while, too.
    let result = copy(|copy| copy.lag = 100_000);
    failed(
        &result,
        &format!("{SETUP}runlist events at 0xc00500 reads 0x1"),
        0,
    );
    let result = copy(|copy| copy.lag = 5000);
    failed(
        &result,
        &format!("{STOP}channel 1 at 0xc22004 reads 0xc8"),
        2,
    );
}

/// The chip says where the channels are.
#[test]
fn the_channel_table_may_be_elsewhere() {
    let unexpected = "NOTE: this runlist's channel table is at a place that we did not expect";
    has_not(&go(|_| {}).0, unexpected);
    for table in [0xc2_8000, 0xc4_0000, 0xc9_e000] {
        let result = copy(|copy| copy.table = table);
        passed_with(&result, unexpected);
        assert!(writes(&result.0).contains(&(table + 4, 2)));
        assert!(!writes(&result.0).iter().any(|(o, _)| *o == C));
    }
    // It is never the graphics engine's, wherever that is.
    let result = copy(|copy| copy.values = vec![(0xc0_0004, 0xc2_200b)]);
    failed(
        &result,
        &format!("{LOOK}0xc00404 runlist's channel table: 0x00c2200b: that is not what"),
        0,
    );
    let result = copy(|copy| {
        copy.table = 0xc2_0000;
        copy.values = vec![(0xc0_0004, NO)];
    });
    failed(&result, LOOK, 0);
}

/// An event of the channel itself is a failure, even if the copy is good. Two
/// registers that tell of an error without an event make a loud note.
#[test]
fn errors_that_nobody_reports_are_found() {
    for (bits, text) in [
        (0x10, "its PBDMA had a fault"),
        (0x20, "its engine had a fault"),
    ] {
        for stage in [0, 1] {
            let result = copy(|copy| copy.events = vec![(stage, 50, C, bits)]);
            failed(
                &result,
                &format!("{STOP}the GPU reports a fault: 0xc22004"),
                2,
            );
            has(&result.0, text);
        }
    }
    for (offset, bits, text) in [
        (L + 0x108, 1 << 13, "the runlist could not be fetched"),
        (CE + 0x18, 2, "launch error: 0x00000002, alignment"),
    ] {
        let result = copy(|copy| copy.events = vec![(1, 50, offset, bits)]);
        passed_with(&result, "NOTE: AN ERROR WITHOUT AN EVENT");
        has(&result.0, text);
    }
    has_not(&go(|_| {}).0, "AN ERROR WITHOUT AN EVENT");
}

/// A register that does not answer must not hide that a write was refused.
#[test]
fn a_silent_register_hides_no_refusal() {
    let result = copy(|copy| {
        copy.refuse = vec![0xbb_0090];
        // First asked while the channel runs.
        copy.values = vec![(CE + 0x10, 0)];
        copy.after_submit = vec![(CE + 0x10, NO), (L + 0x100, NO)];
    });
    failed(
        &result,
        &format!("{A}the GPU refused an access or had an error"),
        1,
    );
}

/// Mark B alone is missing: which part of the copy engines works for which?
#[test]
fn without_mark_b_the_map_of_the_engines_is_told() {
    let result = copy(|copy| copy.marks[1].0 = EVER);
    failed(&result, &format!("{B}mark B did not come"), 2);
    has(&result.0, "0x104100 copy engine of this part: 0x0000000f");
    has(&result.0, "0x104114 copy engine of this part: 0x00000003");
    let result = copy(|copy| copy.marks[0].0 = EVER);
    has_not(&result.0, "0x104100");
}

/// Too hot, or something wrong with the PMU, after everything went well: there
/// is a report all the same.
#[test]
fn the_last_moment_has_a_report_too() {
    let (good, _) = go(|_| {});
    let time = {
        let events = good.events();
        let is_last = |e: &Event| matches!(e, Said(line) if line.contains("behind the channel's memory are unchanged"));
        let at = events.iter().position(is_last).unwrap();
        let access = |e: &&Event| matches!(e, Read(_) | Wrote(..));
        let chip = good.chip.borrow();
        chip.times[events[..at].iter().filter(access).count()]
    };
    let result = go(|board| board.stop_at = Some((time - 1000, Reason::TooHot)));
    failed(
        &result,
        &format!("{LAST}told to stop: the chip is too hot"),
        2,
    );
}

/// Faults from before step 6, and what the driver may clear of them.
#[test]
fn old_faults_are_cleared() {
    let old = |bits: u32| copy(move |copy| copy.raise(0x10_0e60, bits));
    for bits in [0x8000_0000, 0x4, 0x8000_0081] {
        let result = old(bits);
        passed_with(&result, "NOTE: an old memory fault, cleared: 0x100e60");
        assert!(writes(&result.0).contains(&(0x10_0e60, bits)));
    }
    // An error of the fault buffers stays, and is noted.
    let result = old(0x400);
    passed(&result);
    assert!(!writes(&result.0).iter().any(|(o, _)| *o == 0x10_0e60));
    has(&result.0, "error of a fault buffer");
    // One that cannot be cleared.
    let result = copy(|copy| {
        copy.raise(0x10_0e60, 1 << 31);
        copy.stays = vec![(0x10_0e60, 1 << 31)];
    });
    failed(
        &result,
        &format!("{SETUP}memory fault, state at 0x100e60"),
        0,
    );
}

#[test]
fn what_is_not_kept_ends_the_setup() {
    for (offset, bits) in [
        (CE + 0x14, 8),
        (L + 0x300, 1),
        (L + 0x28, 1),
        (P + 0x108, 1 << 13),
        (L + 0x100, 1 << 12),
        // An event of our own PBDMA that never goes from the runlist's.
        (L + 0x100, 1 << 16),
        (L + 0x100, 1 << 18),
        (0x1714, 1),
    ] {
        let part = if offset == 0x1714 { MEMORY } else { SETUP };
        // Read back wrong: with these bits changed.
        let result = copy(|copy| copy.stays = vec![(offset, bits)]);
        failed(&result, part, 0);
        has(&result.0, &format!("at {offset:#08x} reads 0x"));
    }
    // "Idle" may come back at once.
    passed(&copy(|copy| copy.stays = vec![(L + 0x100, 0x30)]));
    // A channel with old faults is cleared.
    let result = copy(|copy| copy.raise(C, 0x10));
    passed(&result);
    let clears = writes(&result.0);
    let clears = clears.iter().filter(|w| **w == (C, 0xffff_ffff));
    assert_eq!(clears.count(), 2);
}

/// Every write of the step, refused: before the submit there is no channel, and
/// after it there is a stop.
#[test]
fn a_refused_write_ends_it() {
    for (offset, rung, why) in [
        (0x600, 0, SETUP),
        (CE + 0x14, 0, SETUP),
        (L + 0x300, 0, SETUP),
        (L + 0x28, 0, SETUP),
        (P + 0x108, 0, SETUP),
        (L + 0x100, 0, SETUP),
        (0x7_0000, 0, MEMORY),
        (0x10_0cb8, 0, MEMORY),
        (0x10_0cbc, 0, MEMORY),
        (0x1714, 0, MEMORY),
        (L + 0x80, 0, SUBMIT),
        (L + 0x88, 0, SUBMIT),
        (C, 0, SUBMIT),
        (0xbb_0090, 1, A),
        (L + 0x98, 2, STOP),
    ] {
        let result = copy(|copy| copy.refuse = vec![offset]);
        failed(&result, why, rung);
        has(&result.0, "the GPU refused an access or had an error");
    }
}

#[test]
fn each_wait_for_the_memory_ends() {
    for (index, value) in [(0, 0x0200_8000), (1, 0x0210_0000), (2, 0x0210_0000)] {
        let result = copy(|copy| copy.mmu[index] = value);
        failed(
            &result,
            &format!("{MEMORY}memory unit state at 0x100c80 did not get there in 50 ms"),
            0,
        );
    }
    let result = copy(|copy| copy.mmu[1] = 0xbadf_8155);
    failed(&result, MEMORY, 0);
    has(&result.0, "it gave only error answers");
    let result = copy(|copy| copy.bar2_busy = u32::MAX);
    failed(
        &result,
        &format!("{MEMORY}state of BAR1 and BAR2 at 0x001710 did not get there in 10 ms"),
        0,
    );
    let result = copy(|copy| copy.values = vec![(0x7_0000, 1)]);
    failed_with(
        &result,
        &format!("{MEMORY}memory flush at 0x070000"),
        NOT_WRITTEN,
        0,
    );
}

#[test]
fn the_submit() {
    passed(&copy(|copy| copy.submitted = 499_000));
    let result = copy(|copy| copy.submitted = EVER);
    let why = "runlist submit, state at 0xc0048c did not get there in 500 ms";
    failed(
        &result,
        &format!("{SUBMIT}{why}: its last value is 0x8000"),
        0,
    );
    // Its address does not get there: no submit, so there is nothing to stop.
    for offset in [L + 0x80, L + 0x84] {
        let result = copy(|copy| copy.values = vec![(offset, 0x5000)]);
        failed(&result, &format!("{SUBMIT}runlist's address"), 0);
        assert!(!writes(&result.0).iter().any(|(o, _)| *o == L + 0x88));
        has_not(&result.0, "one try to stop the channel");
    }
    // Too late is a failure, too.
    let result = copy(|copy| copy.submitted = 501_000);
    failed(&result, &format!("{SUBMIT}{why}: its last value is 0x"), 0);
    // An error answer is not "done".
    let result = copy(|copy| copy.after_submit = vec![(L + 0x8c, NO)]);
    failed(
        &result,
        &format!("{SUBMIT}{why}: it gave only error answers"),
        0,
    );
    // A bad group.
    let result = copy(|copy| copy.after_submit = vec![(L + 0x100, 1 << 12)]);
    failed(
        &result,
        &format!("{SUBMIT}the GPU reports a fault: 0xc00500 runlist events: 0x00001000, a wrong"),
        0,
    );
    // The channel does not get enabled.
    let result = copy(|copy| copy.after_submit = vec![(C, 0)]);
    failed(
        &result,
        &format!("{SUBMIT}channel 1 at 0xc22004 reads 0x0"),
        0,
    );
}

#[test]
fn the_marks() {
    for (which, part, name) in [(0, A, "A"), (1, B, "B")] {
        let rung = which + 1;
        passed(&copy(|copy| copy.marks[which].0 = 990_000));
        let result = copy(|copy| copy.marks[which].0 = EVER);
        let why = format!("{part}mark {name} did not come in 1000 ms. The channel's page says");
        failed(&result, &why, rung);
        has(&result.0, "but they were not finished");
        // After the limit there is one more look, and then the report's.
        for (late, is_seen) in [(1_001_000, true), (1_020_000, false)] {
            let result = go(|board| {
                // A look at the temperature comes before the last one.
                board.boundary_takes = 2000;
                let mut chip = board.chip.borrow_mut();
                chip.copy.as_mut().unwrap().marks[which].0 = late;
            });
            let too_late = format!("{part}mark {name} came too late, after 100");
            failed(&result, if is_seen { &too_late } else { &why }, rung);
            has(&result.0, "so the mark did come, too late");
        }
        let result = copy(|copy| copy.marks[which].1 = 0x100);
        failed(&result, &format!("{part}mark {name} is 0x"), rung);
    }
}

/// Whatever the GPU reports ends the wait at once, with its text.
#[test]
fn a_fault_while_the_channel_runs() {
    for (offset, bits, text) in [
        (P + 0x108, 1 << 24, "the engine is in reset, or was"),
        (
            P + 0x108,
            1 << 31,
            "the instance block has no valid signature",
        ),
        (P + 0x108, 1 << 21, "a method the host does not take"),
        (P + 0x148, 1 << 3, "a method the copy engine does not know"),
        (P + 0x148, 1 << 4, "a class the copy engine does not know"),
        (CE + 0x10, 4, "launch error"),
        (CE + 0x10, 0x10, "fault at the method buffer"),
        (0x10_0e60, 1 << 31, "a fault is recorded"),
        // Only dropped: no fault buffer, and no valid bit.
        (
            0x10_0e60,
            1 << 3,
            "a fault of BAR2, the method buffer, was dropped",
        ),
        (
            0x10_0e60,
            1 << 7,
            "a fault of a copy engine or another was dropped",
        ),
        (0x10_0e60, 1 << 10, "error of a fault buffer"),
        (0x10_0e60, 1 << 16, "error of a fault buffer"),
        (L + 0x100, 1, "a context switch took too long"),
        (L + 0x100, 1 << 12, "a wrong group in the runlist"),
        (L + 0x200, 1 << 30, "it had a fault"),
    ] {
        for (stage, part) in [(0, A), (1, B)] {
            // With and without the mark: a mark does not make it good.
            for never in [true, false] {
                let result = copy(|copy| {
                    copy.events = vec![(stage, 50, offset, bits)];
                    if never {
                        copy.marks[stage].0 = EVER;
                    }
                });
                let part = if never || stage == 0 { part } else { COMPARE };
                failed(&result, part, stage + 1);
                has(&result.0, "the GPU reports a fault: ");
                has(&result.0, text);
                if never {
                    // It does not wait for the end.
                    has_not(&result.0, "did not come");
                }
            }
        }
    }
}

/// The copy itself: every way in which the target is wrong.
#[test]
fn a_wrong_copy_is_found() {
    for (at, why) in [
        (0, "a byte at"),
        (0x8001, "a byte at"),
        (0xffff, "a byte at"),
    ] {
        let result = copy(|copy| copy.strays = vec![(1, 600, Place::Target, 0x1_0000 + at, 0x80)]);
        failed(&result, &format!("{COMPARE}the copy is wrong: {why}"), 2);
    }
    let result = copy(|copy| copy.copied.0 = EVER);
    failed(&result, &format!("{COMPARE}the copy is wrong"), 2);
    has(&result.0, "the target: not one byte was copied");
    let result = copy(|copy| copy.copied.1 = 0xfffc);
    failed(&result, &format!("{COMPARE}the copy is wrong"), 2);
    // It ends only after its mark. The report takes long, so it is there then.
    let result = copy(|copy| copy.copied.0 = 2500);
    failed(&result, &format!("{COMPARE}the copy is wrong"), 2);
    has(
        &result.0,
        "the copy is complete NOW. It ended after its mark",
    );
    // Right at first, and changed while the channel is taken off.
    let result = copy(|copy| copy.on_save = vec![(Place::Target, 0x1_0010, 7)]);
    failed(
        &result,
        &format!("{LAST}the copy was right at first and is not any more"),
        2,
    );
}

/// Whatever the GPU changes in memory that it may not.
#[test]
fn every_wrong_write_is_found() {
    let byte =
        |place: Place, at: usize| copy(move |copy| copy.strays = vec![(1, 700, place, at, 1)]);
    for (place, at, name) in [
        (Place::Target, 0xffff, "target, byte 0xffff"),
        (Place::Target, 0x2_0000, "target, byte 0x20000"),
        (Place::Target, 0x2_ffff, "target, byte 0x2ffff"),
        (Place::Source, 0, "source, byte 0x0"),
        (Place::Source, 0x1_0001, "source, byte 0x10001"),
        (Place::Marks, 4, "marks, byte 0x4"),
        (Place::Marks, 0x44, "marks, byte 0x44"),
        (Place::Marks, 0xfff, "marks, byte 0xfff"),
        (Place::User, 0x200, "own page, byte 0x200"),
        (Place::Ring, 8, "ring, byte 0x8"),
        (Place::Ring, 0x800, "ring, byte 0x800"),
        (Place::Runlist, 0x20, "runlist, byte 0x20"),
        (Place::Instance, 0x200, "instance block, byte 0x200"),
        (Place::Instance, 0xffc, "instance block, byte 0xffc"),
        (Place::Bar2, 0x200, "instance block of BAR2, byte 0x200"),
        (
            Place::Buffer,
            usize::MAX,
            "page before the method buffer, byte 0xfff",
        ),
        (
            Place::Buffer,
            0x4000,
            "page behind the method buffer, byte 0x0",
        ),
    ] {
        let result = byte(place, at);
        let why = format!("{LAST}the memory of the channel is not right: its {name}");
        failed(&result, &why, 2);
    }
    let result = byte(Place::Commands, 0x200);
    failed(
        &result,
        &format!("{LAST}the memory of the channel is not right: its commands"),
        2,
    );
    for place in [Place::Tables, Place::TablesOfBar2] {
        let result = byte(place, 0x18);
        let why = format!("{LAST}the memory of the channel is not right: its page tables");
        failed(&result, &why, 2);
    }
    // Behind all that was handed out, and in the guards.
    for at in [SIZE - 1, 0] {
        let mut address = 0;
        let result = go(|board| {
            let region = board.region.as_ref().unwrap();
            // The first byte of the free part, or one of the guard behind.
            address = if at == 0 {
                region.rest().start() + (2 << 20)
            } else {
                region.span().1 - 1
            };
            let mut chip = board.chip.borrow_mut();
            chip.copy.as_mut().unwrap().strays = vec![(1, 700, Place::Memory(address), 0, 1)];
        });
        let why = if at == 0 {
            format!("{LAST}memory that nobody was given has changed, first at {address:#x}")
        } else {
            format!("{LAST}a guard band has changed, first at {address:#x}")
        };
        failed_with(&result, &why, STRAY, 2);
    }
}

/// What the chip may write is told, and does not end it.
#[test]
fn the_chips_own_pages_may_change() {
    let save = |place, at, word| copy(move |copy| copy.on_save = vec![(place, at, word)]);
    // It leaves something of its own in the method buffer after a clean save.
    let result = save(Place::Buffer, 4, 0x1234);
    passed_with(
        &result,
        "NOTE: the chip has written to the method buffer, first at byte 0x4",
    );
    has(&result.0, "It begins with 0x0 0x1234");
    // Methods in there are left over from a fault.
    let result = save(Place::Buffer, 0, 3);
    let why = format!("{LAST}the memory of the channel is not right: its method buffer, byte 0x0");
    failed(&result, &why, 2);
    let result = save(Place::User, 0x6c, 5);
    passed_with(
        &result,
        "NOTE: the channel's own page has changed at byte 0x6c",
    );
    let result = save(Place::User, 0x88, 1);
    passed_with(
        &result,
        "has read 1 entries of its ring. NOTE: that should be 2",
    );
}

#[test]
fn the_stop() {
    passed(&copy(|copy| copy.leaves = [100_000, 199_000]));
    for state in [1, 5, 6, 7] {
        passed(&copy(|copy| {
            copy.state = state;
            copy.leaves = [1000, 3000];
        }));
        let result = copy(|copy| {
            copy.state = state;
            copy.leaves = [40, EVER];
        });
        let why = format!("{STOP}the channel did not leave in 200 ms: PBDMA 0x5b501bc, engine 0x");
        failed(&result, &why, 2);
        has(&result.0, "the copy engine stands still");
        has(
            &result.0,
            "the channel is off its PBDMA and NOT off its engine",
        );
        assert!(writes(&result.0).contains(&(CE + 0x1c, 0x100)));
        let result = copy(|copy| {
            copy.state = state;
            copy.leaves = [EVER; 2];
            copy.holds = false;
        });
        failed(&result, &format!("{STOP}the channel did not leave"), 2);
        has(&result.0, "the copy engine does not stand still when asked");
        has(&result.0, "stopped after ");
    }
    // A state that nobody knows is not "gone".
    for state in [2, 3, 4] {
        let result = copy(|copy| {
            copy.state = state;
            copy.leaves = [EVER; 2];
        });
        failed(&result, &format!("{STOP}the channel did not leave"), 2);
        passed(&copy(|copy| copy.state = state));
    }
    // The engine cannot be put into reset either.
    let result = copy(|copy| {
        copy.leaves = [EVER; 2];
        copy.after_submit = vec![(0x600, 0x103c)];
    });
    has(&result.0, "NOT stopped after ");
    has(&result.0, "the copy engine is NOT in reset");
    assert_eq!(result.1, Err(UNKNOWN));
}

/// An event keeps the PBDMA from letting go, so it is cleared. But nothing
/// that raised one is a pass.
#[test]
fn an_event_in_the_stop_is_cleared_and_fails() {
    let result = copy(|copy| {
        copy.leaves = [5000, 6000];
        copy.at_preempt = Some((P + 0x108, 1 << 25));
    });
    failed(
        &result,
        &format!("{STOP}the GPU reports a fault: 0x041108 PBDMA events 0: 0x02000000, a wrong"),
        2,
    );
    assert!(writes(&result.0).contains(&(P + 0x108, 1 << 25)));
}

/// "No valid context" comes back until its reason is gone, and there are two.
#[test]
fn no_valid_context_is_cleared_in_both_ways() {
    let stopping = |board: &Orin| {
        board
            .chip
            .borrow()
            .copy
            .as_ref()
            .unwrap()
            .written_to_stop
            .clone()
    };
    // The runlist has a copy engine: the PBDMA is told of contexts.
    let result = copy(|copy| {
        copy.context = Some(Context::NeedsTarget);
        copy.marks[1].0 = EVER;
    });
    failed(&result, &format!("{B}the GPU reports a fault: 0x041148"), 2);
    has(&result.0, "a method for an engine without a valid context");
    has(&result.0, "the channel is off its PBDMA and off its engine");
    assert_eq!(stopping(&result.0), [(L + 0x94, 1), (P + 0xac, 0x3_0000)]);
    // It has none: the methods are thrown away.
    let result = copy(|copy| {
        copy.context = Some(Context::NeedsMethods);
        copy.marks[1].0 = EVER;
        copy.values = vec![(L, 0)];
    });
    failed(&result, &format!("{B}the GPU reports a fault: 0x041148"), 2);
    has(&result.0, "the channel is off its PBDMA and off its engine");
    let written = stopping(&result.0);
    let places: Vec<_> = written.iter().map(|(o, _)| *o).collect();
    assert_eq!(places, [L + 0x94, P + 0xc0, P + 0xc8, P + 0xd0, P + 0xd8]);
    assert!(written[1..].iter().all(|(_, value)| value >> 31 == 0));
}

/// Faults of the channel are forgotten before it is disabled, as NVIDIA does.
#[test]
fn a_faulted_channel_is_disabled() {
    let result = copy(|copy| {
        copy.events = vec![
            (0, 50, 0x10_0e60, 1 << 31),
            (0, 50, 0x10_0e5c, 0x8000_0002),
            (0, 50, C, 0x30),
        ];
        copy.marks[0].0 = EVER;
    });
    failed(&result, A, 1);
    has(&result.0, "valid, nothing in a page table");
    let written = result
        .0
        .chip
        .borrow()
        .copy
        .as_ref()
        .unwrap()
        .written_to_stop
        .clone();
    assert_eq!(written, [(L + 0x94, 1), (C, 0x11), (C, 0x21)]);
}

#[test]
fn the_report_explains_itself() {
    let result = copy(|copy| {
        copy.marks[0].0 = EVER;
        copy.raise(CE + 0x18, 2);
        // A second PBDMA, which our board's copy engine does not have.
        copy.values = vec![(L + 0x14, 0x8004_1803)];
        copy.after_submit = vec![(P + 0x14, 0), (P + 0x84, 0x1234)];
    });
    failed(&result, &format!("{A}mark A did not come"), 1);
    let all = text(&result.0);
    for wanted in [
        ">> read the engines, at 0x000600",
        ">> read the channel, at 0xc22004",
        "0xc22004 channel 1: 0x000000c2, enabled, on a PBDMA, on an engine",
        ">> read the PBDMA, at 0x041108",
        "0x041084 PBDMA command header: 0x00001234",
        "PBDMA schedule state: 0x00012001, has group 1",
        ">> read the runlist, at 0xc00400",
        ">> read the copy engine, at 0x104510",
        "0x104518 copy engine launch error: 0x00000002, alignment",
        ">> read the second PBDMA, at 0x041908",
        ">> read BAR2, at 0x001714",
        "the channel's page, words 16 to 19, 22 to 24, 34 to 36: [0, 0, 0, 0, 0, 0, 0, 1, 1, 0]",
        "mark A: 0x00000000, wanted 0x",
        "the method buffer begins with 0x0 0x0",
        "the target begins with ",
        "one try to stop the channel: write 0xc00494, 0xc22004 and 0xc00498",
    ] {
        assert!(all.contains(wanted), "no '{wanted}' in:\n{all}");
    }
    // Nothing is cleared before all of it was read.
    let events = step_6(&result.0);
    let line = |wanted: &str| {
        let is = |e: &Event| matches!(e, Said(l) | Announced(l) if l.starts_with(wanted));
        events.iter().position(is).unwrap()
    };
    let report = &events[line("Step 6 has failed")..line("one try to stop")];
    let ours = |e: &&Event| matches!(e, Wrote(o, _) if !of_pmu(*o));
    assert_eq!(report.iter().find(ours), None);
}

/// Work must stop, and there is no more time: in every wait.
#[test]
fn it_stops_when_told() {
    // When each part of a good run begins.
    let (good, _) = go(|board| {
        let mut chip = board.chip.borrow_mut();
        let copy = chip.copy.as_mut().unwrap();
        slow(copy);
    });
    let begins = |wanted: &str| {
        let chip = good.chip.borrow();
        let (mut accesses, mut found) = (0, None);
        for event in &chip.events {
            match event {
                Read(_) | Wrote(..) => accesses += 1,
                Said(line) | Announced(line) if line.starts_with(wanted) => {
                    found = Some(chip.times[accesses]);
                }
                _ => {}
            }
        }
        found.unwrap()
    };
    for (line, rung, part) in [
        ("GPU step 6: ", 0, LOOK),
        ("submit the runlist", 0, SUBMIT),
        ("ring the doorbell 0xbb0090. Stage A", 1, A),
        ("ring the doorbell 0xbb0090. Stage B", 2, B),
        ("disable the channel", 2, STOP),
    ] {
        let time = begins(line) + 30_000;
        let result = go(|board| {
            slow(board.chip.borrow_mut().copy.as_mut().unwrap());
            board.stop_at = Some((time, Reason::TooHot));
        });
        failed(
            &result,
            &format!("{part}told to stop: the chip is too hot"),
            rung,
        );
    }
    let result = go(|board| {
        board.boundary_takes = 90_000;
        board.boundary_slow_from = begins("GPU step 6: ");
    });
    let all = text(&result.0);
    assert!(all.contains("it took longer than 10000 ms"), "{all}");
    assert_eq!(result.1, Err(UNKNOWN));
}

fn slow(copy: &mut Copy) {
    copy.submitted = 200_000;
    copy.marks = [(300_000, 0), (300_000, 0)];
    copy.leaves = [100_000, 150_000];
}

#[test]
fn a_fast_clock_ends_it() {
    let fast = Treatment::AnswerOn([409_000_000, 0]);
    // The rate is asked for in the steps before, too.
    let result = with(|chip| chip.treat_in_step_6 = Some((22, 1 << 24 | 41, fast)));
    failed(
        &result,
        &format!("{LOOK}the GPC 0 clock runs at 409000000 Hz"),
        0,
    );
}

/// NVIDIA's program goes on: what it says comes out in every wait, and when it
/// is gone the step ends.
#[test]
fn the_pmu_is_served_in_every_wait() {
    // How old the program is when step 6 begins.
    let age = {
        let (board, _) = go(|_| {});
        let events = board.events();
        let access = |e: &&Event| matches!(e, Read(_) | Wrote(..));
        let all = events.iter().filter(access).count();
        let in_6 = step_6(&board).iter().filter(access).count();
        let start = events
            .iter()
            .filter(access)
            .position(|e| *e == Wrote(0x10_b388, 1));
        let chip = board.chip.borrow();
        chip.times[all - in_6] - chip.times[start.unwrap()]
    };
    let says = |after: u64| {
        with(|chip| {
            slow(chip.copy.as_mut().unwrap());
            let pmu = chip.pmu.as_mut().unwrap();
            for n in 0..30u8 {
                let line = [b"line ", &[b'A' + n][..], b"\0"].concat();
                pmu.log.push((age + after + u64::from(n) * 100_000, line));
            }
        })
    };
    let result = says(1000);
    passed(&result);
    let all = text(&result.0);
    for n in 0..15u8 {
        let line = format!("PMU says: line {}", char::from(b'A' + n));
        assert!(all.contains(&line), "no '{line}' in:\n{all}");
    }
    let halts = pmu(|pmu| pmu.later.push((age + 1_000_000, 0x10_b388, 0x90)));
    let all = text(&halts.0);
    assert!(all.contains("the PMU's program: it has halted"), "{all}");
    assert_eq!(halts.1, Err(UNKNOWN));
    let gone = with(|chip| {
        // Everything takes almost as long as it may: a shorter step ends well,
        // and then the watch finds out.
        let copy = chip.copy.as_mut().unwrap();
        copy.submitted = 490_000;
        copy.marks = [(990_000, 0), (990_000, 0)];
        copy.leaves = [150_000, 190_000];
        let pmu = chip.pmu.as_mut().unwrap();
        pmu.closed.push((age, EVER));
    });
    let all = text(&gone.0);
    assert!(
        all.contains("the PMU was closed or gave only error answers"),
        "{all}"
    );
    // Closed for a while is nothing.
    passed(&pmu(|pmu| {
        pmu.closed.push((age + 1_000_000, age + 1_050_000))
    }));
}

/// The files that the person at the board writes.
#[test]
fn the_choice_from_two_files() {
    let usual = Choice::USUAL;
    assert_eq!(parse_choice(None, None), Ok(usual));
    for (content, case) in [
        (&b"1"[..], Case::Low),
        (b"2\r\n", Case::NotCleaned),
        (b" 3\n", Case::High),
    ] {
        assert_eq!(
            parse_choice(Some(content), None),
            Ok(Choice { case, ..usual })
        );
    }
    for (content, form) in [(&b"1\n"[..], Form::HostMark), (b"2", Form::OwnMark)] {
        assert_eq!(
            parse_choice(None, Some(content)),
            Ok(Choice { form, ..usual })
        );
    }
    for wrong in [
        &b""[..],
        b"0",
        b"4",
        b"1x",
        b"11",
        b"1 2",
        b"-1",
        b"\xef\xbb\xbf2",
        b"2                ",
    ] {
        assert!(parse_choice(Some(wrong), None).is_err(), "{wrong:?}");
        assert!(parse_choice(None, Some(wrong)).is_err(), "{wrong:?}");
    }
    assert!(parse_choice(None, Some(b"3")).is_err());
}

// The memory of the channel, without a board.

const SEED: u64 = 0x0123_4567_89ab_cdef;

fn checked(region: &mut Region, form: Form) -> Result<CheckedChannel, Wrong> {
    let inside = (region.base(), region.base() + SIZE);
    let contents = Contents::new(SEED);
    let built = build(region, None, contents, form).unwrap();
    CheckedChannel::check(built, contents, form, inside, |_| {})
}

fn word(address: u64) -> u32 {
    // SAFETY: a word of a piece of the test's region.
    unsafe { (address as *const u32).read_volatile() }
}

/// All words of a page that are not zero, against the plan's tables.
fn page(start: u64, wanted: &[(u64, u32)]) {
    let found = (0..1024).map(|i| (i * 4, word(start + i * 4)));
    let found: Vec<_> = found.filter(|(_, word)| *word != 0).collect();
    let wanted: Vec<_> = wanted.iter().copied().filter(|(_, w)| *w != 0).collect();
    assert_eq!(found, wanted);
}

/// Written down by hand from NVIDIA's headers, before the code.
#[test]
fn the_structures_are_those_of_the_plan() {
    for form in [Form::HostMark, Form::OwnMark] {
        lend(|mut region| {
            let memory = checked(&mut region, form).unwrap();
            let start = memory.each().map(|piece| piece.address());
            let [own, of_bar2] = memory.roots();
            let low = |address: u64| address as u32;
            let high = |address: u64| (address >> 32) as u32;
            let mut instance = vec![
                (0x010, 0xc76f),
                (0x030, 0x102),
                (0x048, 0x0040_0000),
                (0x04c, 0x0009_0000),
                (0x084, 0x2040_0000),
                (0x094, 0x3000_0001),
                (0x0ac, 0x0003_0000),
                (0x0f4, 0x1000),
                (0x0f8, 0x8000_0000),
                (0x0fc, 0x0001_0000),
                (0x200, low(own) | 0xc07),
                (0x204, high(own)),
                (0x20c, 0xcafe_ca11),
                (0x220, 0x0020_0000),
                (0x298, 1),
                (0x2a0, low(own) | 0xc07),
                (0x2a4, high(own)),
            ];
            instance.extend((1..64).map(|i| (0x2a0 + 16 * i, 1)));
            page(start[0], &instance);
            page(
                start[1],
                &[(0x200, low(of_bar2) | 0xc07), (0x204, high(of_bar2))],
            );
            page(start[2], &[]);
            page(
                start[3],
                &[
                    (0, 0x8003_0001),
                    (4, 1),
                    (8, 1),
                    (16, low(start[2]) | 0xf0),
                    (20, high(start[2])),
                    (24, low(start[0]) | 1),
                    (28, high(start[0])),
                ],
            );
            let own_mark = form == Form::OwnMark;
            let length = if own_mark { 18 << 10 } else { 0x6000 };
            page(
                start[4],
                &[
                    (0, 0x0041_0000),
                    (4, 0x2800),
                    (8, 0x0041_0100),
                    (12, length),
                ],
            );
            let [a, b] = Contents::new(SEED).numbers();
            let mark = |place, number, when| {
                [
                    0x2001_0017,
                    place,
                    0x2001_0018,
                    0,
                    0x2001_0019,
                    number,
                    0x2001_001a,
                    0,
                    0x2001_001b,
                    when,
                ]
            };
            let copy = [
                0x2002_8100,
                0,
                0x0045_0000,
                0x2006_8102,
                0,
                0x0049_0000,
                0x1_0000,
                0x1_0000,
                0x1_0000,
                1,
                0x2001_80c0,
            ];
            let second = if own_mark {
                [
                    &[0x2001_8000, 0xc7b5, 0x2003_8090, 0, 0x0042_0040, b][..],
                    &copy,
                    &[0x18e],
                ]
                .concat()
            } else {
                let class = [0x2001_8000, 0xc7b5];
                let mark = mark(0x0042_0040, b, 0x0010_0001);
                [&class[..], &copy, &[0x185], &mark].concat()
            };
            let first = mark(0x0042_0000, a, 1);
            let at = |start: u64, words: &[u32]| -> Vec<(u64, u32)> {
                (start..).step_by(4).zip(words.iter().copied()).collect()
            };
            page(start[5], &[at(0, &first), at(0x100, &second)].concat());
            page(start[6], &[]);
            for i in 0..4 {
                page(start[10] + i * 4096, &[]);
            }
        });
    }
}

/// The source and the target differ in every byte, every boot has other
/// values, and the marks are neither zero nor like an error answer.
#[test]
fn the_contents_cannot_be_mistaken() {
    use super::channel::What;
    let [one, two] = [1, 2].map(Contents::new);
    for at in (0..3 << 16).step_by(8) {
        let first = one.long(What::First, at);
        assert_eq!(first ^ one.long(What::Untouched, at), u64::MAX);
        assert_ne!(first, one.long(What::Second, at));
        assert_ne!(first, two.long(What::First, at));
        assert_ne!(first, one.long(What::First, at + 8));
    }
    for seed in 0..100_000 {
        let [a, b] = Contents::new(seed).numbers();
        assert_ne!(a, b);
        for number in [a, b] {
            assert!(![0, 0xbadf, 0xbad0, 0xffff].contains(&(number >> 16)));
        }
    }
}

/// Every bit of every structure is looked at, before the submit.
#[test]
fn the_reader_sees_every_changed_bit() {
    lend(|mut region| {
        let memory = checked(&mut region, Form::HostMark).unwrap();
        let used = [
            // Piece, and how much of it is changed bit by bit.
            (0, 4096),
            (1, 4096),
            (3, 4096),
            (4, 4096),
            (5, 4096),
        ];
        for (piece, length) in used {
            let start = memory.each()[piece].address();
            for at in 0..length {
                for bit in 0..8 {
                    // Far from what is in use, one bit of each byte is enough.
                    if at > 0x700 && bit != at % 8 {
                        continue;
                    }
                    let address = (start + at) as *mut u8;
                    // SAFETY: a byte of the test's region.
                    unsafe { address.write_volatile(address.read_volatile() ^ 1 << bit) };
                    let found = memory.look(0);
                    let known = |wrong: &Wrong| match wrong {
                        Wrong::Byte(name, first) => *name == NAMES[piece] && *first as u64 == at,
                        Wrong::Command(..) => piece == 5,
                        _ => false,
                    };
                    let is_right = found.as_ref().is_err_and(known);
                    assert!(is_right, "{} {at:#x}.{bit}: {found:?}", NAMES[piece]);
                    // SAFETY: the same.
                    unsafe { address.write_volatile(address.read_volatile() ^ 1 << bit) };
                }
            }
        }
        assert_eq!(memory.look(0), Ok(()));
    });
}

/// Commands that would do something else, each with its reason.
#[test]
fn commands_that_we_do_not_want_are_refused() {
    lend(|mut region| {
        let memory = checked(&mut region, Form::HostMark).unwrap();
        let commands = memory.each()[5].address();
        for (at, value, why) in [
            // The launch: addresses in memory, for source and target.
            (0x100 + 13 * 4, 0x1185, "a copy with addresses in memory"),
            (0x100 + 13 * 4, 0x2185, "a copy with addresses in memory"),
            (0x100 + 13 * 4, 0x18e, "a launch word that does not fit"),
            (0x100 + 13 * 4, 0x187, "another launch word"),
            // The two methods that say which memory a physical address is in.
            (0x100 + 12 * 4, 0x2001_8098, "a method that we do not know"),
            (0x100 + 12 * 4, 0x2001_8099, "a method that we do not know"),
            // The target in the source.
            (
                0x100 + 7 * 4,
                0x0045_0000,
                "a copy to where nothing may be written",
            ),
            // A page too long, and more lines.
            (0x100 + 10 * 4, 0x1_1000, "a copy of more than one line"),
            (0x100 + 11 * 4, 2, "a copy of more than one line"),
            // The mark in the commands.
            (
                0x100 + 15 * 4,
                0x0041_0040,
                "a mark where nothing may be written",
            ),
            (
                0x100 + 1 * 4,
                0xc7b6,
                "another class than the copy engine's",
            ),
            (0, 0x2001_0002, "a method that we do not know"),
            (0, 0x6001_0017, "a header of another kind"),
            (0x24, 3, "another use of the host's semaphore"),
        ] {
            let address = commands + at;
            let was = word(address);
            // SAFETY: a word of the test's region.
            unsafe { (address as *mut u32).write_volatile(value) };
            let found = memory.look(0);
            let is_right = matches!(found, Err(Wrong::Command(what, _)) if what.starts_with(why));
            assert!(is_right, "{at:#x} {value:#x}: {found:?}");
            // SAFETY: the same.
            unsafe { (address as *mut u32).write_volatile(was) };
        }
        assert_eq!(memory.look(0), Ok(()));
    });
}

/// The first copy has a right that exists once, and so has the memory.
#[test]
fn there_is_no_second_channel() {
    lend(|mut region| {
        assert!(region.take_channel().is_some());
        assert!(region.take_channel().is_none());
    });
}

#[test]
fn the_gpu_may_never_write_high_memory() {
    use super::page_tables::{Rights, Tables};
    lend(|mut region| {
        let source = high().take_source().unwrap();
        let mut tables = Tables::new(region.take(5 * 4096, 4096).unwrap());
        let refused = tables.map(&source, 0x44_0000, Rights::READ_WRITE);
        assert_eq!(refused, Err("the GPU may never write to this memory"));
        assert_eq!(tables.map(&source, 0x44_0000, Rights::READ), Ok(()));
    });
}

/// Whatever goes wrong, only registers of step 6 are touched, and of runlists,
/// PBDMAs, channels and copy engines only ours. The simulator panics else; this
/// looks at the list itself.
#[test]
fn step_6_may_touch_only_its_own_list() {
    let covered = |offset: u32, write: bool| {
        regs::STEP_6.iter().any(|register| {
            let rows = (0..).map_while(|i| register.row(i));
            let mut rows = rows.filter(|row| !write || !matches!(row.allowed(), regs::Use::Read));
            rows.any(|row| row.offset() == offset)
        })
    };
    for (result, name) in [
        (go(|_| {}), "good"),
        (copy(|copy| copy.leaves = [EVER; 2]), "stuck"),
        (copy(|copy| copy.marks[0].0 = EVER), "no mark"),
    ] {
        for event in step_6(&result.0) {
            match event {
                Read(offset) => assert!(covered(offset, false), "{name}: {offset:#x}"),
                Wrote(offset, _) => assert!(covered(offset, true), "{name}: {offset:#x}"),
                _ => {}
            }
        }
    }
    // Interrupt enables, clock gating, BAR1, the graphics runlist's doorbell.
    for never in [0x4_2170, 0x4_2190, L + 0x140, L + 0x50, 0x1704, 0x7_0004] {
        assert!(!covered(never, true), "{never:#x}");
    }
    assert!(covered(P2 + 0x108, false));
}
