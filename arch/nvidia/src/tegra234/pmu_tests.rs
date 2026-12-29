// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step 5 on the simulated board, with invented programs.

use alloc::{format, string::String, vec, vec::Vec};

use smallaios_kernel::work_gate::Reason;

use super::acr_tests::files;
use super::falcons::places;
use super::pmu_memory::build;
use super::pmu_simulator::{Pmu, EVER};
use super::pmu_walk::WalkedPmu;
use super::region::tests::lend;
use super::regs;
use super::simulator::Event::{self, Announced, Read, Said, Wrote};
use super::simulator::{Chip, Orin, Treatment, SECOND};
use super::steps::{ask_for_power_cut, go_through, run, Board, End};

const STRAY: End = End::SwitchOff("a write outside the GPU's memory");
const UNKNOWN: End = End::SwitchOff("a GPU step failed after it had changed the GPU");
const NOT_WRITTEN: End = End::SwitchOff("a GPU step failed, and what the GPU wrote is not known");
const START: Event = Wrote(0x10_b388, 1);

fn go_to(limit: u32, change: impl FnOnce(&mut Orin)) -> (Orin, End) {
    lend(|region| {
        let mut board = Orin::with_programs(region, files());
        change(&mut board);
        let end = run(&mut board, limit);
        board.region = None;
        (board, end)
    })
}

fn go(change: impl FnOnce(&mut Orin)) -> (Orin, End) {
    go_to(5, change)
}

fn with(change: impl FnOnce(&mut Chip)) -> (Orin, End) {
    go(|board| change(&mut board.chip.borrow_mut()))
}

fn pmu(change: impl FnOnce(&mut Pmu)) -> (Orin, End) {
    with(|chip| change(chip.pmu.as_mut().unwrap()))
}

/// Step 5 without the watch, for tests with many runs. It must pass, with the
/// good run's log.
fn passes_with_log(change: impl FnOnce(&mut Pmu), log: &[String]) -> Orin {
    let board = lend(|region| {
        let mut board = Orin::with_programs(region, files());
        change(board.chip.borrow_mut().pmu.as_mut().unwrap());
        let end = go_through(&mut board, 5).map(|running| running.is_some());
        assert_eq!(end, Ok(true), "{}", text(&board));
        board.region = None;
        board
    });
    assert_eq!(says(&board), log);
    assert_eq!(starts(&board), 1);
    assert_eq!(board.chip.borrow().flags, [0; 3]);
    no_long_gap(&board);
    board
}

/// What the PMU's program says.
fn says(board: &Orin) -> Vec<String> {
    let all = text(board);
    let lines = all
        .lines()
        .filter_map(|line| line.strip_prefix("PMU says: "));
    lines.map(String::from).collect()
}

/// The text of step 5 and what follows.
fn text(board: &Orin) -> String {
    let all = board.text();
    all[all.find("GPU step 5: ").expect("no step 5")..].into()
}

fn has(board: &Orin, wanted: &str) {
    let all = text(board);
    assert!(all.contains(wanted), "no '{wanted}' in:\n{all}");
}

fn has_not(board: &Orin, wanted: &str) {
    let all = text(board);
    assert!(!all.contains(wanted), "'{wanted}' in:\n{all}");
}

fn step_5(board: &Orin) -> Vec<Event> {
    let events = board.events();
    let first = |e: &Event| matches!(e, Said(line) if line.starts_with("GPU step 5: "));
    let start = events.iter().position(first).expect("no step 5");
    events[start..].to_vec()
}

fn starts(board: &Orin) -> u32 {
    let starts = board.chip.borrow().pmu.as_ref().unwrap().starts;
    let written = step_5(board).iter().filter(|e| **e == START).count();
    assert_eq!(starts as usize, written);
    starts
}

/// From the first moment of step 5 on, nobody waits longer for the
/// temperature monitor.
fn no_long_gap(board: &Orin) {
    let step_5_begins = {
        // The access times are those of all reads and writes.
        let chip = board.chip.borrow();
        let access = |e: &&Event| matches!(e, Read(_) | Wrote(..));
        let after = step_5(board).iter().filter(access).count();
        chip.times[chip.times.len() - after]
    };
    let looks = board.boundaries.windows(2);
    let looks = looks.filter(|pair| pair[1] >= step_5_begins);
    let longest = looks.map(|pair| pair[1] - pair[0]).max().unwrap();
    assert!(longest < SECOND / 10, "{longest} us:\n{}", text(board));
}

fn passed((board, end): &(Orin, End)) {
    assert_eq!(*end, End::CutThePower, "{}", text(board));
    has(
        board,
        "GPU step 5 of 5 done\nNow the GPU is watched for 120 s",
    );
    has(
        board,
        "watched for 120 of 120 s: guard bands and the 4 MiB behind unchanged",
    );
    assert!(text(board).contains("\nat the end of the watch: PMU boot ROM"));
    has_not(board, "FAILED");
    assert_eq!(starts(board), 1);
    no_long_gap(board);
}

fn passed_with(result: &(Orin, End), note: &str) {
    passed(result);
    has(&result.0, note);
}

fn ended((board, end): &(Orin, End), why: &str, wanted: End, count: u32) {
    has(board, &format!("Step 5 has failed {why}"));
    assert_eq!(*end, wanted, "{}", text(board));
    assert_eq!(starts(board), count, "{}", text(board));
    // The report has the flags and the PMU's state, whatever was wrong.
    let all = text(board);
    let report = &all[all.find("Step 5 has failed").unwrap()..];
    assert!(report.contains("flags left by step 5: ring"));
    assert!(report.contains("0x10a0f4 PMU state: "));
    assert!(report.contains(">> read memory faults, from 0x100e4c"));
    let last = all.lines().last().unwrap();
    assert!(last.ends_with("STILL ON appears: CUT THE POWER AT ONCE"));
    no_long_gap(board);
}

/// Failed in the step itself.
fn failed(result: &(Orin, End), why: &str, wanted: End, count: u32) {
    ended(result, why, wanted, count);
    let reason = &why[why.find(": ").unwrap() + 2..];
    has(&result.0, &format!("GPU step 5 of 5 FAILED: {reason}"));
    has_not(&result.0, "Now the GPU is watched");
}

fn no_start(result: &(Orin, End), why: &str) {
    failed(
        result,
        &format!("before the PMU's start: {why}"),
        UNKNOWN,
        0,
    );
    has_not(&result.0, "read FECS");
}

fn after_start(result: &(Orin, End), why: &str) {
    let part = "after the PMU's start, before its first message";
    failed(result, &format!("{part}: {why}"), UNKNOWN, 1);
    has_not(&result.0, "read FECS");
}

fn in_commands(result: &(Orin, End), why: &str) {
    let part = "with the two commands for the PMU";
    failed(result, &format!("{part}: {why}"), UNKNOWN, 1);
}

fn in_cores(result: &(Orin, End), why: &str) {
    in_cores_with(result, why, UNKNOWN);
}

fn in_cores_with(result: &(Orin, End), why: &str, end: End) {
    let part = "with FECS and GPCCS";
    failed(result, &format!("{part}: {why}"), end, 1);
}

fn in_watch(result: &(Orin, End), why: &str, end: End) {
    ended(result, &format!("in the watch after it: {why}"), end, 1);
    has(&result.0, "GPU step 5 of 5 done");
    has(
        &result.0,
        &format!("The watch after GPU step 5 FAILED: {why}"),
    );
}

/// Everything that step 5 writes, in order. A change here changes what happens
/// on the board.
#[test]
fn a_good_run_writes_exactly_this() {
    let result = go(|_| {});
    passed(&result);
    let board = result.0;
    let events = step_5(&board);
    let writes = events.iter().filter_map(|event| match event {
        Wrote(offset, value) => Some((*offset, *value)),
        _ => None,
    });
    // What serves the log, whose lines may come in other portions.
    let of_log = |(offset, _): &(u32, u32)| matches!(offset, 0x10_a1c0 | 0x10_a83c);
    let writes: Vec<_> = writes
        .filter(|write| !of_log(write) && *write != (0x10_a004, 0xc0))
        .collect();
    let base = {
        let (_, low) = writes.iter().find(|(o, _)| *o == 0x10_a040).unwrap();
        *low
    };
    // Start values 1 page, dump 2, surface 256, trace 4, instance block 1.
    let tables = u64::from(base) + 264 * 4096 + (writes_high(&writes) << 32);
    let flush = |offset| (offset, 1);
    let wanted = [
        (0x17_e2b4, 0x00b0_0000),
        (0x10_0c80, 0x0210_8000),
        (0x10_0800, 0x0200_0004),
        (0x4c20, 0x0200_0004),
        flush(0x7_0000),
        flush(0x7_0000),
        (0x10_0cb8, (tables >> 12 << 4) as u32 + 2),
        (0x10_0cbc, 0x8000_0001),
        (0x10_a040, base),
        (0x10_a044, 0x8060_0000 + writes_high(&writes) as u32),
        (0x10_b388, 1),
        // The flag that the PMU's closed door leaves.
        (0x1100, 4),
        (0x10_a4cc, 1),
        (0x50_01d0, 3),
        (0x50_5e08, 0),
        (0x50_0c1c, 0),
        (0x50_4e08, 1),
        (0x50_0c14, 1),
        (0x50_5608, 2),
        (0x50_0c18, 2),
        (0x50_4608, 3),
        (0x50_0c10, 3),
        (0x10_a804, 1),
        (0x10_a4cc, 2),
        (0x10_a804, 2),
        (0x10_a4cc, 3),
        (0x41_a130, 2),
        (0x40_9800, 0),
        (0x40_9804, 1),
        (0x40_9818, 0),
        (0x40_9130, 2),
        (0x40_9b00, 0),
        (0x40_9800, 0),
        (0x40_9500, 0x3fff_ffff),
        (0x40_9504, 0x21),
        (0x40_9800, 0),
        (0x40_9500, 0),
        (0x40_9504, 0x10),
        flush(0x7_0000),
        flush(0x7_0010),
        flush(0x7_0000),
    ];
    // Every ten seconds of the watch, and after it.
    let in_watch = [0x7_0000, 0x7_0010, 0x7_0000].map(flush).repeat(12 + 1);
    assert_eq!(writes, [&wanted[..], &in_watch].concat());
    // What it reports to us is taken off it, and nothing else.
    let cleared = events.iter().filter_map(|event| match event {
        Wrote(0x10_a004, value) => Some(*value),
        _ => None,
    });
    let cleared: Vec<_> = cleared.collect();
    assert!(!cleared.is_empty() && cleared.iter().all(|value| *value == 0xc0));
    has_not(&board, "has no log that we know");
    has_not(&board, "is open before its start");
    // Once, for what was refused before the PMU opened.
    assert_eq!(text(&board).matches("when we asked it").count(), 1);
}

fn writes_high(writes: &[(u32, u32)]) -> u64 {
    let (_, high) = writes.iter().find(|(o, _)| *o == 0x10_a044).unwrap();
    u64::from(high & 0xffff)
}

/// Both commands, byte by byte, and never another one.
#[test]
fn the_two_commands() {
    let mut init = super::pmu_simulator::init_message();
    // It begins at 40, so ours at the next multiple of 32.
    init[36] = 40;
    for (heap, change) in [(32, false), (64, true)] {
        let result = pmu(|pmu| {
            if change {
                pmu.init = init;
            }
        });
        passed(&result);
        let board = result.0;
        let chip = board.chip.borrow();
        let commands = &chip.pmu.as_ref().unwrap().commands;
        let mut region = vec![0; 2048];
        region[4..12].copy_from_slice(&[40, 0, heap, 0, 0x0a, 12, 3, 1]);
        region[12..20].copy_from_slice(&[0x80, 0, 20, 0, heap + 20, 0, 0, 0]);
        region[20] = 0x0a;
        region[32] = 1;
        let mut load = vec![0; 2048];
        load[0] = 1;
        load[4..12].copy_from_slice(&[52, 0, heap, 0, 0x0a, 12, 3, 2]);
        load[12..20].copy_from_slice(&[0x80, 0, 32, 0, heap + 20, 0, 0, 0]);
        load[20..22].copy_from_slice(&[0x0a, 3]);
        load[32] = 0x0c;
        assert_eq!(*commands, [region, load]);
    }
}

#[test]
fn what_a_good_run_says() {
    let (board, _) = go(|_| {});
    let text = text(&board);
    let mut rest = &text[..];
    for line in [
        "clocks: GPC 0 306000000 Hz",
        ">> read the PMU, 0x10a3c0, 0x10a0f4, 0x10b388, 0x10b65c, 0x10a7b0, 0x10a008",
        "PMU: reset 0x0, state 0x1a733, core 0x10, boot ROM 0x0",
        "GPC 0: PES 0x3 with TPCs 0x3 and 0xc",
        ">> read and write 0x17e2b4",
        "memory for the PMU: start values 0x",
        ">> write 0x070000 twice: memory flush. Then 0x100cb8 and 0x100cbc",
        ">> write the PMU's mailboxes 0x10a040 and 0x10a044",
        ">> start the PMU: write 0x10b388. From here its closed program runs until the power goes \
         off",
        "PMU boot ROM result: 0x3 after 20000 us",
        "PMU state: 0x18733 after ",
        "NOTE: the PMU was closed when we asked it, 2 times so far. Bus error flags 0x4, cleared",
        "the PMU's program is there: status 0, its heap has 2048 bytes, ours from 32",
        "TPCs 0 to 3 are at the places 3, 1, 2, 0: read back right",
        ">> write 0x10a804: give the PMU the command \"set region\"",
        "\"set region\" came back: 0a000000 00000000 01020304",
        ">> write 0x10a804: give the PMU the command \"load\"",
        "\"load\" came back: 0a030000 00000000 01020304",
        "signed mark 0xaf88 0x0 0x0 0x0",
        ">> start GPCCS with 0x41a130, write 0x409800, 0x409804 and 0x409818, start FECS with \
         0x409130: two more closed programs",
        "FECS, ready: there after ",
        "FECS says: the image of a context has 0x7d500 bytes",
        "PMU: memory errors 0x0",
        "the 4 MiB behind the PMU's memory are unchanged",
        "GPU step 5 of 5 done",
        "Now the GPU is watched for 120 s. Do not cut the power yet",
        ">> read FECS and GPCCS, 0x409100, 0x41a100 and 0x400100, now and once a second",
        "at the start of the watch: PMU boot ROM 0x3, FECS ready word 0x7d500, error word 0x0",
        "at the start of the watch: FECS core 0x0, GPCCS core 0x0, graphics interrupts 0x0",
        ">> write 0x070000, 0x070010 and the first again",
        "watched for 10 of 120 s: guard bands and the 4 MiB behind unchanged",
        "watched for 120 of 120 s: guard bands and the 4 MiB behind unchanged",
        "at the end of the watch: FECS core 0x0, GPCCS core 0x0",
        "the 4 MiB behind the PMU's memory are unchanged",
    ] {
        let at = rest.find(line);
        let at = at.unwrap_or_else(|| panic!("no '{line}' from here on:\n{rest}"));
        rest = &rest[at + line.len()..];
    }
    // The log, whole and in order.
    let log: Vec<_> = text
        .lines()
        .filter_map(|line| line.strip_prefix("PMU says: "))
        .collect();
    let line = |letter: &str, length| letter.repeat(length);
    assert_eq!(
        log,
        [
            line("a", 60),
            line("b", 40),
            line("c", 70),
            line("d", 50),
            line("e", 46)
        ]
    );
    has_not(&board, "more lines");
    // The terms came once, before the first signed program.
    let all = board.text();
    assert_eq!(all.matches("NVIDIA's licence").count(), 1);
}

/// Every write has a line before it that names its register. Those that serve
/// the PMU come between other lines, and have one for all.
#[test]
fn if_the_chip_stops_at_a_write_the_last_line_names_it() {
    let (board, _) = go(|_| {});
    let (mut line, mut serving) = (String::new(), String::new());
    for event in step_5(&board) {
        match event {
            Announced(text) => {
                if text.starts_with("look after the PMU") {
                    serving = text.clone();
                }
                line = text;
            }
            // Clears a flag after an access of ours was refused.
            Wrote(0x1100, 4) => {}
            Wrote(offset, _) => {
                let name = format!("{offset:#08x}");
                let one_of_many = matches!(offset, 0x50_4e08..0x50_6000 | 0x50_0c14..0x50_0c20)
                    && line.contains("the PES in use, and the TPCs' numbers");
                let served = matches!(offset, 0x10_a004 | 0x10_a1c0 | 0x10_a83c | 0x10_a4cc)
                    && serving.contains(&name);
                let same = line.starts_with("write the last three again")
                    && [0x40_9800, 0x40_9500, 0x40_9504].contains(&offset);
                assert!(
                    line.contains(&name) || one_of_many || served || same,
                    "{name}: {line}"
                );
            }
            _ => {}
        }
    }
}

#[test]
fn a_limit_of_4_does_not_touch_the_pmu() {
    let (board, end) = go_to(4, |_| {});
    assert_eq!(end, End::RunOn);
    assert!(board.text().ends_with("GPU step 4 of 4 done"));
    assert_eq!(board.chip.borrow().pmu.as_ref().unwrap().starts, 0);
}

#[test]
fn afterwards_somebody_is_asked_to_cut_the_power() {
    let (mut board, end) = go(|_| {});
    assert_eq!(end, End::CutThePower);
    for _ in 0..3 {
        let accesses = board.chip.borrow().reads_and_writes;
        let (before, looks) = (board.now(), board.boundaries.len());
        assert_eq!(ask_for_power_cut(&mut board), Ok(()));
        let took = board.now() - before;
        assert!((10 * SECOND..11 * SECOND).contains(&took), "{took}");
        assert!(board.boundaries.len() > looks + 1000);
        assert!(text(&board)
            .lines()
            .last()
            .unwrap()
            .contains("CUT THE POWER NOW"));
        assert_eq!(board.chip.borrow().reads_and_writes, accesses);
    }
    no_long_gap(&board);
}

/// Too hot after the watch: the board goes off at once, and says why.
#[test]
fn work_that_must_stop_after_the_watch_switches_the_board_off() {
    for (reason, why) in [
        (Reason::TooHot, "too hot while NVIDIA's programs still run"),
        (Reason::TemperatureUnknown, "temperature unknown while NV"),
        (Reason::FanStopped, "the fan stopped while NVIDIA's prog"),
        (Reason::PoweringOff, "told to stop while NVIDIA's program"),
    ] {
        for later in [0, 5 * SECOND] {
            let (mut board, end) = go(|_| {});
            assert_eq!(end, End::CutThePower);
            let begins = board.now();
            board.stop_at = Some((begins + later, reason));
            let result = ask_for_power_cut(&mut board);
            assert!(result.unwrap_err().starts_with(why), "{result:?}");
            assert!(board.now() - begins < later + SECOND / 5);
            has(
                &board,
                &format!("NVIDIA's programs must stop, and only the power stops them: {reason}"),
            );
            assert!(text(&board).ends_with("CUT THE POWER AT ONCE"));
            assert_eq!(text(&board).contains("CUT THE POWER NOW"), later > 0);
        }
    }
}

#[test]
fn the_pmu_is_not_started_when_it_is_not_as_it_must_be() {
    let rest = |offset, value| pmu(|pmu| pmu.at_rest.insert(0, (offset, value)));
    no_start(&rest(0x10_a3c0, 1), "the PMU is in reset or does not");
    no_start(&rest(0x10_b388, 0x80), "the PMU's program: its core runs");
    no_start(&rest(0x10_b65c, 3), "the PMU's program: the boot ROM says");
    for offset in [0x10_a3c0, 0x10_a0f4, 0x10_b388, 0x10_b65c, 0x10_a7b0] {
        no_start(&rest(offset, 0xbadf_1201), "PMU ");
        no_start(&rest(offset, u32::MAX), "PMU ");
    }
    // This would prove nothing later, and is only told.
    passed_with(
        &rest(0x10_a0f4, 0x1_8733),
        "NOTE: the PMU is open before its start",
    );
    passed(&rest(0x10_a008, 0xbadf_1201));
}

/// Worked out by hand from NVIDIA's rule.
const PLACES: [([u32; 2], [u32; 4]); 6] = [
    ([0x3, 0xc], [3, 1, 2, 0]),
    ([0x5, 0xa], [3, 1, 2, 0]),
    ([0x9, 0x6], [1, 3, 2, 0]),
    ([0x6, 0x9], [3, 1, 0, 2]),
    ([0xa, 0x5], [1, 3, 0, 2]),
    ([0xc, 0x3], [1, 3, 0, 2]),
];

/// The rule once more, and slowly: try every TPC, build what is left, count.
fn slow_places(masks: [u32; 2]) -> [u32; 4] {
    let lists = masks.map(|mask| {
        let list: Vec<u32> = (0..4).filter(|tpc| mask & (1 << tpc) != 0).collect();
        list
    });
    let all: Vec<u32> = lists.concat();
    let mut left = vec![0, 1, 2, 3];
    let mut order = Vec::new();
    while !left.is_empty() {
        let mut best = (0, 0);
        for tpc in &left {
            let served = lists.iter().filter(|list| {
                list.iter()
                    .any(|other| other != tpc && left.contains(other))
            });
            let count = served.count();
            if count >= best.0 {
                best = (count, *tpc);
            }
        }
        left.retain(|tpc| *tpc != best.1);
        order.push(best.1);
    }
    let place = |tpc| all.iter().position(|other| other == tpc).unwrap() as u32;
    [0, 1, 2, 3].map(|number| place(&order[number]))
}

#[test]
fn every_tpc_gets_its_number() {
    for (masks, wanted) in PLACES {
        assert_eq!(places(masks), Some(wanted), "{masks:x?}");
        assert_eq!(slow_places(masks), wanted, "{masks:x?}");
        let result = with(|chip| {
            chip.values.push((0x50_0c30, masks[0]));
            // Other bits mean something else.
            chip.values.push((0x50_0c34, masks[1] | 0x100));
        });
        passed(&result);
        for (number, place) in (0..).zip(wanted) {
            let events = step_5(&result.0);
            for offset in [0x50_4608 + 0x800 * place, 0x50_0c10 + 4 * place] {
                let writes = events
                    .iter()
                    .filter(|e| matches!(e, Wrote(o, _) if *o == offset));
                assert_eq!(writes.collect::<Vec<_>>(), [&Wrote(offset, number)]);
            }
        }
    }
    let good = PLACES.map(|(masks, _)| masks);
    for a in 0..256 {
        for b in 0..256 {
            assert_eq!(places([a, b]).is_some(), good.contains(&[a, b]));
        }
    }
}

#[test]
fn another_gpc_than_ours_ends_it_before_the_start() {
    let value = |offset, value| with(|chip| chip.values.push((offset, value)));
    let why = ", and we know only 2 PES with two TPCs each";
    for (offset, wrong) in [
        (0x50_0c30, 0x7),
        (0x50_0c30, 0x1),
        (0x50_0c34, 0x3),
        (0x50_0c50, 1),
        (0x50_0c50, 7),
    ] {
        let result = value(offset, wrong);
        no_start(&result, "");
        has(&result.0, why);
    }
    let both = value(0x50_0c34, 0x3);
    has(&both.0, "at 0x500c30 reads 0x30003, and we know");
    no_start(
        &value(0x50_0c50, 0xbadf_1201),
        "PES that are there at 0x500c50",
    );
}

/// A refused write ends it, one that does not stay is only told.
#[test]
fn the_settings_before_the_start() {
    let read = |offset, value| with(|chip| chip.values.push((offset, value)));
    for (offset, wrong) in [
        (0x17_e2b4, 0x10_0000),
        (0x10_0c80, 0x0810_8000),
        (0x10_0800, 4),
        (0x4c20, 4),
        (0x4c7c, 4),
    ] {
        let result = read(offset, wrong);
        passed_with(&result, "NOTE: not as wanted. Going on");
        assert_eq!(text(&result.0).matches("not as wanted").count(), 1);
    }
    for offset in [0x17_e2b4, 0x10_0c80, 0x10_0800, 0x4c20] {
        for flags in [[0x100, 0, 0], [0, 1, 0], [0, 0, 8]] {
            let result = with(|chip| chip.refuse.push((offset, flags)));
            no_start(&result, "the GPU refused an access");
        }
        let result = with(|chip| chip.refuse.push((offset, [1, 0, 0])));
        no_start(&result, "the register ring has a fault");
    }
    for (offset, wrong) in [(0x10_a040, 1), (0x10_a044, 1)] {
        no_start(&read(offset, wrong), "PMU mailbox ");
        let result = with(|chip| chip.refuse.push((offset, [0x100, 0, 0])));
        no_start(&result, "the GPU refused an access");
    }
    // Bits that are set already stay set.
    let set = [
        (0x17_e2b4, 0x00b0_0000),
        (0x10_0c80, 0x0a00_0000),
        (0x10_0800, 0x0200_0004),
    ];
    let result = pmu(|pmu| pmu.kept.extend(set));
    passed(&result);
    has_not(&result.0, "not as wanted");
    for (offset, value) in [
        (0x17_e2b4, 0x00b0_0000),
        (0x10_0c80, 0x0210_8000),
        (0x10_0800, 0x0200_0004),
        (0x4c20, 0x0200_0004),
    ] {
        assert!(step_5(&result.0).contains(&Wrote(offset, value)));
    }
    // Nothing went to the memory unit before it was ready, or after.
    let never = read(0x10_0c80, 0);
    no_start(&never, "memory unit control at 0x100c80 did not get there");
    assert!(!step_5(&never.0).contains(&Wrote(0x10_0cbc, 0x8000_0001)));
    let result = read(0x10_0c80, 0x10_0000);
    no_start(&result, "memory unit control at 0x100c80 did not get there");
    assert!(step_5(&result.0).contains(&Wrote(0x10_0cbc, 0x8000_0001)));
}

#[test]
fn the_boot_rom_and_the_lock() {
    after_start(
        &pmu(|pmu| pmu.boot = (1000, 2)),
        "the boot ROM did not accept the PMU's program, result 0x2",
    );
    let result = pmu(|pmu| pmu.boot = (EVER, 3));
    after_start(
        &result,
        "PMU boot ROM result at 0x10b65c did not get there in 1000 ms",
    );
    // An error answer has the bits of a pass.
    let result = pmu(|pmu| pmu.boot = (1000, 0xbadf_0003));
    after_start(&result, "PMU boot ROM result at 0x10b65c did not get");
    let result = pmu(|pmu| pmu.opens = EVER);
    after_start(
        &result,
        "PMU state at 0x10a0f4 did not get there in 3000 ms: its last value is 0x1a733",
    );
    has(&result.0, "the PMU is closed: nothing more was read");
    // And those of an open lock.
    let result = pmu(|pmu| pmu.silent = u32::MAX);
    after_start(
        &result,
        "PMU state at 0x10a0f4 did not get there in 3000 ms: it gave only error answers",
    );
    for late in [900_000, 2_900_000] {
        passed(&pmu(|pmu| {
            pmu.opens = late;
            pmu.init_at = late;
        }));
    }
}

/// Between two rounds the PMU may close at any moment. That is told, and what
/// we had in hand comes again. Each read of the PMU's in turn is refused, as if
/// it had just closed: every fourth here, since each is a whole run.
fn close_the_door_at(part: usize) {
    let good = passes_with_log(|_| {}, &says(&go(|_| {}).0));
    let log = says(&good);
    let all = pmu_reads(&good, |_| true);
    assert!(all.len() > 350, "{}", all.len());
    for number in all.into_iter().skip(part).step_by(4) {
        passes_with_log(|pmu| pmu.refuse_reads.push(number), &log);
    }
}

#[test]
fn a_door_that_closes_in_our_face_does_no_harm_1() {
    close_the_door_at(0);
}

#[test]
fn a_door_that_closes_in_our_face_does_no_harm_2() {
    close_the_door_at(1);
}

#[test]
fn a_door_that_closes_in_our_face_does_no_harm_3() {
    close_the_door_at(2);
}

#[test]
fn a_door_that_closes_in_our_face_does_no_harm_4() {
    close_the_door_at(3);
}

/// The numbers of the reads of these registers of the PMU's, as the simulator
/// counts them, from its start to the end of the step.
fn pmu_reads(board: &Orin, wanted: impl Fn(u32) -> bool) -> Vec<usize> {
    let events = step_5(board);
    let start = events.iter().position(|e| *e == START).unwrap();
    let reads = events
        .iter()
        .enumerate()
        .filter_map(|(at, event)| match event {
            Read(offset @ 0x10_a000..0x10_c000) => Some((at, *offset)),
            _ => None,
        });
    let numbered = reads.enumerate();
    let numbered = numbered.filter(|(_, (at, offset))| *at > start && wanted(*offset));
    numbered.map(|(number, _)| number).collect()
}

/// A PMU that sends an event with the answer, and closes itself while we take
/// both: neither is lost, and neither is taken twice.
#[test]
fn two_messages_and_a_closed_door() {
    let event = |pmu: &mut Pmu| {
        for reply in &mut pmu.replies {
            reply.messages.push([0x13, 8, 4, 0]);
        }
    };
    let log = says(&pmu(event).0);
    let events = log
        .iter()
        .filter(|line| line.contains("(event of unit 0x13"));
    assert_eq!(events.count(), 2);
    let good = passes_with_log(event, &log);
    // Those of the queue's two positions.
    let reads = pmu_reads(&good, |offset| matches!(offset, 0x10_a4c8 | 0x10_a4cc));
    assert!(reads.len() >= 20, "{}", reads.len());
    for number in reads {
        let refuse = |pmu: &mut Pmu| {
            event(pmu);
            pmu.refuse_reads.push(number);
        };
        passes_with_log(refuse, &log);
    }
}

#[test]
fn refusals_are_told_three_times() {
    let good = go(|_| {}).0;
    let told = |board: &Orin| -> Vec<String> {
        let all = text(board);
        let lines = all.lines();
        let lines = lines.filter_map(|line| line.strip_prefix("NOTE: the PMU was closed"));
        lines
            .map(|line| line.split(". ").next().unwrap().into())
            .collect()
    };
    let first = " when we asked it, 2 times so far";
    assert_eq!(told(&good), [first]);
    // Reads of the PMU's in the watch, a second and more apart.
    let result = pmu(|pmu| pmu.refuse_reads = vec![1000, 1200, 1400, 1600, 1800]);
    passed(&result);
    let more = [3, 4].map(|count| format!(" when we asked it, {count} times so far"));
    assert_eq!(told(&result.0), [&[first.into()], &more[..]].concat());
    assert_eq!(result.0.chip.borrow().flags, [0; 3]);
}

#[test]
fn a_refusal_that_is_not_ours_ends_it() {
    // Nothing of ours was refused before the PMU opened.
    let result = with(|chip| {
        chip.pmu.as_mut().unwrap().silent = 0;
        chip.refuse.push((0x10_b388, [0, 0, 4]));
    });
    in_commands(&result, "the GPU refused an access or had an error (ring ");
    // While we have none ourselves, and the flag alone would look the same.
    let at = |offset, flags| with(|chip| chip.flags_at = Some((offset, flags)));
    for flags in [[0, 0, 4], [1, 0, 0], [0, 1, 0], [0, 0, 8], [0, 0, 0xc]] {
        let result = at(0x40_9280, flags);
        in_cores(&result, "the GPU refused an access or had an error (ring ");
        // The flags are still there for the report.
        let [ring, gpcs, bus] = flags;
        let left = format!("flags left by step 5: ring {ring:#x} {gpcs:#x}, bus {bus:#x}");
        has(&result.0, &left);
    }
    // One of ours, and another error with it.
    let result = with(|chip| chip.refuse.push((0x10_b388, [0, 0, 8])));
    after_start(&result, "the GPU refused an access or had an error");
    // A flag that cannot be cleared hides the next one.
    let result = with(|chip| chip.flags_stay = [0, 0, 4]);
    after_start(&result, "the error flags cannot be cleared");
    // The writes for the TPCs.
    let result = with(|chip| chip.refuse.push((0x50_4e08, [0, 1, 0])));
    in_commands(&result, "the GPU refused an access or had an error");
}

#[test]
fn the_pmus_own_errors_end_it() {
    for bit in [1, 5, 10, 18, 23] {
        let later = (40_000, 0x10_a008, 0xc0 | 1 << bit);
        let result = pmu(|pmu| pmu.later.push(later));
        after_start(&result, "the PMU reports an error, interrupts 0x");
        // It was there before, so it is not the program's.
        passed(&pmu(|pmu| {
            pmu.at_rest.push((0x10_a008, 1 << bit));
            pmu.later.push(later);
        }));
    }
    // Others, and "halted" alone, are no error.
    passed(&pmu(|pmu| pmu.later.push((40_000, 0x10_a008, 0x10))));
    // Before the first command there is none to show.
    let early = pmu(|pmu| pmu.later.push((40_000, 0x10_b388, 0x90)));
    after_start(&early, "the PMU's program: it has halted");
    has_not(&early.0, "last command");
    has_not(&early.0, "last message");
    for bits in [4, 1, 0x8000] {
        let later = (40_000, 0x10_a7b0, bits | 2);
        let result = pmu(|pmu| pmu.later.push(later));
        after_start(&result, "the PMU had a bus error, 0x");
        let result = pmu(|pmu| {
            pmu.at_rest.push((0x10_a7b0, 2));
            pmu.later.push(later);
        });
        after_start(&result, "the PMU had a bus error, 0x");
        passed(&pmu(|pmu| {
            pmu.at_rest.push((0x10_a7b0, bits | 2));
            pmu.later.push(later);
        }));
    }
    let halted = |at| pmu(|pmu| pmu.later.push((at, 0x10_b388, 0x90)));
    after_start(&halted(30_000), "the PMU's program: it has halted");
    in_watch(
        &halted(60 * SECOND),
        "the PMU's program: it has halted",
        UNKNOWN,
    );
}

const INIT: &str = "a message of the PMU's: ";

#[test]
fn the_first_message() {
    let init = |change: &[(usize, u8)]| {
        pmu(|pmu| change.iter().for_each(|(at, byte)| pmu.init[*at] = *byte))
    };
    passed(&init(&[(4, 0xf)]));
    passed(&init(&[(5, 38)]));
    passed(&init(&[(5, 255)]));
    passed_with(
        &init(&[(20, 7)]),
        "status 7, its heap has 2048 bytes, ours from 32. NOTE: a sta",
    );
    for change in [(4, 2), (4, 0), (9, 1)] {
        after_start(&init(&[change]), &format!("{INIT}not the first message"));
    }
    after_start(
        &init(&[(5, 37)]),
        &format!("{INIT}the first message is too short"),
    );
    after_start(
        &init(&[(22, 0)]),
        &format!("{INIT}it wants commands in another queue"),
    );
    // Bytes from 0: 32 and 52 are just enough.
    passed(&init(&[(38, 84), (39, 0)]));
    let small = format!("{INIT}it has no room for a command");
    after_start(&init(&[(38, 83), (39, 0)]), &small);
    after_start(&init(&[(36, 0xe0), (37, 0xff)]), &small);
    // It is not taken when it is refused.
    let refused = init(&[(22, 0)]);
    assert!(!step_5(&refused.0).contains(&Wrote(0x10_a4cc, 1)));
    has(
        &refused.0,
        "last message: 00000000 01400000 00000000 00000000 00000000 00000000 00000000",
    );

    passed(&pmu(|pmu| pmu.init_slot = 15));
    let silent = "the PMU's first message did not come in 3000 ms";
    after_start(&pmu(|pmu| pmu.init_at = EVER), silent);
    passed(&pmu(|pmu| pmu.init_at = 2_900_000));
    for offset in [0x10_a4c8, 0x10_a4cc] {
        let result = pmu(|pmu| pmu.later.push((0, offset, 16)));
        after_start(&result, "PMU messages, ");
    }
}

#[test]
fn a_command_that_goes_wrong() {
    let reply = |which: usize, change: &dyn Fn(&mut super::pmu_simulator::Reply)| {
        pmu(|pmu| change(&mut pmu.replies[which]))
    };
    for (which, name) in [(0, "set region"), (1, "load")] {
        let result = reply(which, &|reply| {
            reply.taken = EVER;
            reply.answered = EVER;
        });
        let not_done = format!("the PMU did not do \"{name}\" in 3000 ms: ");
        in_commands(&result, &format!("{not_done}it did not take the command"));
        let result = reply(which, &|reply| reply.answered = EVER);
        in_commands(
            &result,
            &format!("{not_done}it took the command and gave no"),
        );
        let result = reply(which, &|reply| reply.result = 0x31);
        in_commands(
            &result,
            &format!("the PMU could not do \"{name}\", result 0x31"),
        );
        has(&result.0, "last command: 0");
        let result = reply(which, &|reply| reply.kind = Some([0x0a, 9]));
        in_commands(
            &result,
            "the PMU's program: the answer is to another command",
        );
        let result = reply(which, &|reply| reply.messages[0][3] = 9);
        in_commands(
            &result,
            &format!("{INIT}not an answer to us (0xa 0x2c 0x0 0x9)"),
        );
        let result = reply(which, &|reply| reply.messages[0][0] = 0x1f);
        in_commands(&result, &format!("{INIT}the command is not known"));
        let result = reply(which, &|reply| reply.messages[0][1] = 61);
        in_commands(&result, &format!("{INIT}too long"));
        passed(&reply(which, &|reply| reply.messages[0][1] = 60));
        // What is not for us: a rewind, and two events.
        let result = reply(which, &|reply| {
            for other in [[0, 4, 0, 0], [0x13, 8, 4, 0], [0x14, 12, 0xf8, 77]] {
                reply.messages.insert(0, other);
            }
        });
        passed_with(&result, "PMU says: (event of unit 0x13, 8 bytes)");
        has(&result.0, "PMU says: (event of unit 0x14, 12 bytes)");
        // As long as it may take.
        passed(&reply(which, &|reply| {
            reply.closed.1 = 2_800_000;
            reply.answered = 2_850_000;
        }));
        let result = reply(which, &|reply| {
            reply.closed.1 = EVER;
            reply.answered = EVER;
        });
        in_commands(&result, &format!("{not_done}it did not take"));
        has(&result.0, "the PMU is closed: nothing more was read");
    }
    let result = pmu(|pmu| pmu.later.push((0, 0x10_a804, 1)));
    in_commands(
        &result,
        "the PMU's program: a command waits that is not ours",
    );
    let result = pmu(|pmu| pmu.later.push((0, 0x10_a824, 16)));
    in_commands(&result, "PMU commands, taken at 0x10a824 reads 0x10");
}

/// When something was written after the PMU's start, and what.
fn written(board: &Orin, wanted: u32) -> Vec<(u64, u32)> {
    let chip = board.chip.borrow();
    let access = |e: &&Event| matches!(e, Read(_) | Wrote(..));
    let accesses = chip.events.iter().filter(access);
    let timed: Vec<_> = accesses.zip(&chip.times).collect();
    let (_, start) = timed.iter().find(|(e, _)| **e == START).unwrap();
    let writes = timed.iter().filter_map(|(event, time)| match event {
        Wrote(offset, value) if *offset == wanted => Some((*time - *start, *value)),
        _ => None,
    });
    writes.collect()
}

/// The next access of the PMU's after a command.
fn left_alone_for(board: &Orin, from: u64) -> u64 {
    let chip = board.chip.borrow();
    let access = |e: &&Event| matches!(e, Read(_) | Wrote(..));
    let accesses = chip.events.iter().filter(access);
    let timed: Vec<_> = accesses.zip(&chip.times).collect();
    let (_, start) = timed.iter().find(|(e, _)| **e == START).unwrap();
    let of_pmu =
        |e: &Event| matches!(e, Read(o) | Wrote(o, _) if matches!(o, 0x10_a000..0x10_c000));
    let next = timed
        .iter()
        .find(|(event, time)| of_pmu(event) && **time > *start + from);
    *next.unwrap().1 - *start - from
}

/// The PMU closes itself at once, and nobody may touch it before that.
#[test]
fn after_a_command_the_pmu_is_left_alone() {
    // Without a log, whose lines would take the time.
    let (board, _) = pmu(|pmu| {
        pmu.log.clear();
        pmu.log_wanted = 0;
    });
    let commands = written(&board, 0x10_a804);
    let pauses: Vec<_> = commands
        .iter()
        .map(|(at, _)| left_alone_for(&board, *at))
        .collect();
    assert_eq!(pauses.len(), 2);
    assert!((2000..2500).contains(&pauses[0]), "{pauses:?}");
    assert!((5000..5500).contains(&pauses[1]), "{pauses:?}");
}

/// It closes itself while the line about the command is printed. Nothing was
/// sent yet, so that costs nothing.
#[test]
fn a_command_waits_until_the_pmu_is_open() {
    let good = go(|_| {}).0;
    for (sent, (at, _)) in written(&good, 0x10_a804).into_iter().enumerate() {
        let closed = |to| pmu(|pmu| pmu.closed.push((at - 20_000, to)));
        passed(&closed(at + 50_000));
        passed(&closed(at + 2_900_000));
        let never = closed(EVER);
        in_commands(
            &never,
            "the PMU, open for a command did not come in 3000 ms",
        );
        assert_eq!(written(&never.0, 0x10_a804).len(), sent);
    }
}

fn ended_line(text: &[u8]) -> Vec<u8> {
    [text, &[0]].concat()
}

#[test]
fn the_log_is_read_in_time() {
    // Around the end of the ring, at every place in a word.
    let good = says(&go(|_| {}).0);
    for log_from in 0x3f0 - 70..0x3f0 {
        passes_with_log(|pmu| pmu.log_from = log_from, &good);
    }
    // As large as the memory before what tells of it, and a byte too large.
    passed(&pmu(|pmu| pmu.data = vec![0; 1024]));
    let result = pmu(|pmu| {
        pmu.data = vec![0; 1024 - 256];
        pmu.log.clear();
    });
    after_start(&result, "the PMU's log cannot be read: its size is 0x3f0");
    // Much more than fits, and more lines than we print.
    let result = pmu(|pmu| {
        for number in 0..90u64 {
            let line = ended_line(format!("line {number} {}", "x".repeat(90)).as_bytes());
            pmu.log.push((30_100 + number, line));
        }
    });
    passed_with(&result, " more lines and ");
    // Only a zero ends a line.
    let result = pmu(|pmu| pmu.log.push((30_100, ended_line(b"one\ntwo\x07 \xff\n"))));
    passed_with(&result, "PMU says: one.two. .\n");
    // Long ones are cut into pieces.
    let result = pmu(|pmu| pmu.log.push((30_100, ended_line(&[b'z'; 130]))));
    passed_with(&result, &format!("PMU says: {}\n", "z".repeat(120)));
    has(&result.0, "PMU says: zzzzzzzzzz\n");
}

#[test]
fn a_line_without_an_end_does_not_stop_the_pmu() {
    // It fills the ring, and the program wants room for more.
    let result = pmu(|pmu| {
        pmu.log = vec![
            (30_000, vec![b'q'; 900]),
            (30_001, ended_line(&[b'r'; 300])),
        ];
        pmu.log_wanted = 100;
    });
    passed_with(&result, &format!("PMU says: {}\n", "q".repeat(120)));
    // A short one waits a little, then it is taken as well.
    let result = pmu(|pmu| {
        pmu.log.push((30_100, vec![b's'; 5]));
        pmu.log_wanted = 276;
    });
    passed(&result);
    let last = result
        .0
        .chip
        .borrow()
        .pmu
        .as_ref()
        .unwrap()
        .acknowledged
        .clone();
    assert_eq!(last.last(), Some(&276));
}

/// Text without an end stays in the ring for 100 ms after the last change,
/// unless it fills more than half of it.
#[test]
fn when_a_line_without_an_end_is_taken() {
    let taken = |log: &[(u64, usize)]| {
        let result = pmu(|pmu| {
            let line = |(at, length): &(u64, usize)| (*at, vec![b'u'; *length]);
            pmu.log = log.iter().map(line).collect();
            pmu.log_wanted = 0;
            // The kernel waits for it meanwhile, with a look every millisecond.
            pmu.init_at = 1_000_000;
        });
        passed(&result);
        written(&result.0, 0x10_a83c)
    };
    let all = |log: &[(u64, usize)], from: u64| {
        let taken = taken(log);
        let whole = log.iter().map(|(_, length)| *length as u32).sum();
        let [(at, up_to)] = taken[..] else {
            panic!("{taken:?}")
        };
        assert_eq!(up_to, whole);
        assert!((from..from + 5000).contains(&at), "{log:?}: {at}");
    };
    all(&[(500_000, 505)], 500_000);
    all(&[(500_000, 504)], 600_000);
    all(&[(500_000, 5)], 600_000);
    // More of it came meanwhile.
    all(&[(500_000, 5), (580_000, 5)], 680_000);
}

/// What does not fit or is too much for serial is counted.
#[test]
fn what_nobody_sees_is_counted() {
    let more = |count: u64, length: usize| {
        pmu(|pmu| {
            for number in 0..count {
                let line = ended_line(&vec![b'x'; length]);
                pmu.log.push((30_100 + number, line));
            }
        })
    };
    // With the five before them, 64 lines are printed and no more.
    let result = more(59, 9);
    assert_eq!(says(&result.0).len(), 64);
    has_not(&result.0, "more lines and");
    let result = more(90, 9);
    assert_eq!(says(&result.0).len(), 64);
    has(
        &result.0,
        "NOTE: 31 more lines and 0 bytes of the PMU's log are not shown",
    );
    // Here lines are cut where nothing more fitted.
    let result = more(90, 99);
    let all = text(&result.0);
    let note = all.lines().find(|line| line.contains(" more lines and "));
    let words: Vec<_> = note.unwrap().split(' ').collect();
    let bytes: usize = words[5].parse().unwrap();
    let shown = says(&result.0).concat().matches('x').count();
    assert_eq!(words[1], "0");
    // Of the bytes that are neither, each ended a line.
    let ends = 90 * 100 - shown - bytes;
    assert!(ends > 0 && ends <= 90, "{shown} {bytes}");
}

#[test]
fn text_that_looks_like_an_error_answer_is_text() {
    let result = pmu(|pmu| {
        let mut line = vec![b'k'; 9];
        // Wherever the word begins.
        line.extend([0xdf, 0xba, 0xdf, 0xba, 0xdf, 0xba, 0xdf, 0xba, 0xdf, 0xba]);
        pmu.log.push((30_100, ended_line(&line)));
    });
    passed_with(&result, "PMU says: kkkkkkkkk..........\n");
}

#[test]
fn a_log_that_makes_no_sense() {
    let about = |at: usize, value| pmu(|pmu| pmu.about[at] = value);
    for size in [0, 0x1000, 0x3f2, 0x8000_0000] {
        let result = pmu(|pmu| {
            pmu.log.clear();
            pmu.log_wanted = 0;
            pmu.about[2] = size;
        });
        after_start(&result, "the PMU's log cannot be read: its size is 0x");
    }
    // Without its mark there is none, and the program may do without.
    let result = pmu(|pmu| {
        pmu.about[3] = 0;
        pmu.log.clear();
        pmu.log_wanted = 0;
    });
    passed_with(&result, "NOTE: the PMU has no log that we know");
    let result = about(3, 0);
    after_start(&result, "the PMU's first message did not come");
    let result = pmu(|pmu| pmu.later.push((0, 0x10_a81c, 0x3f0)));
    after_start(
        &result,
        "the PMU's log cannot be read: where it writes is 0x3f0",
    );
    let result = pmu(|pmu| pmu.later.push((0, 0x10_a83c, 0x3f0)));
    after_start(
        &result,
        "the PMU's log cannot be read: where we begin is 0x3f0",
    );
    // The program does not hear that we have read.
    let result = pmu(|pmu| pmu.lost.push((0x10_a83c, u32::MAX)));
    after_start(&result, "PMU log, read at 0x10a83c reads 0x0 after a write");
}

/// What the report says of it when the program stopped in the middle.
#[test]
fn the_rest_of_the_log_is_in_the_report() {
    let result = pmu(|pmu| {
        pmu.later.push((90_000, 0x10_b388, 0x90));
        pmu.log.push((89_900, b"last words".to_vec()));
        pmu.log_wanted = usize::MAX;
    });
    after_start(&result, "the PMU's program: it has halted");
    has(&result.0, "PMU says: last words");
    let events = step_5(&result.0);
    let first = |e: &Event| matches!(e, Said(line) if line.starts_with("Step 5 has failed"));
    let from = events.iter().position(first).unwrap();
    // The report acknowledges nothing, and writes only what it must.
    for event in &events[from..] {
        if let Wrote(offset, _) = event {
            assert!(
                matches!(offset, 0x10_a1c0 | 0x7_0000 | 0x7_0010),
                "{event:x?}"
            );
        }
    }
}

#[test]
fn fecs_must_say_that_it_is_ready() {
    let fecs = |said: Vec<(u64, u32)>| pmu(|pmu| pmu.fecs = said);
    let not_ready =
        |value| format!("FECS is not ready: FECS ready word reads {value:#x}, FECS error word 0x0");
    for value in [2, 0x98, 0x21, 0x1_0001] {
        in_cores(&fecs(vec![(500, value)]), &not_ready(value));
    }
    in_cores(&fecs(vec![]), &not_ready(0));
    in_cores(&fecs(vec![(500, 0xbadf_0001)]), &not_ready(0));
    passed(&fecs(vec![(2_900_000, 1)]));
    // Its error word explains it, but is no failure alone.
    let result = pmu(|pmu| {
        pmu.fecs.clear();
        pmu.fecs_error = 0x98;
    });
    in_cores(
        &result,
        "FECS is not ready: FECS ready word reads 0x0, FECS error word 0x98",
    );
    passed_with(
        &pmu(|pmu| pmu.fecs_error = 0x32),
        "NOTE: FECS error word at 0x409818 reads 0x32",
    );
    // An old "ready" that cannot be cleared.
    let result = with(|chip| chip.values.push((0x40_9800, 1)));
    in_cores(
        &result,
        "FECS ready word at 0x409800 reads 0x1 after a write, wanted 0x0",
    );
}

#[test]
fn fecs_must_know_the_size_of_a_context() {
    let size = |value| pmu(|pmu| pmu.size = (1000, value));
    for good in [0x1_0000, 0x20_0000, 0x7_d500] {
        passed(&size(good));
    }
    passed_with(
        &size(0x7_d501),
        "0x7d501 bytes. NOTE: not a multiple of 256",
    );
    for bad in [0, 1, 0xffff, 0x20_0001, 0x7fff_ffff] {
        let why = format!("FECS gives {bad:#x} as the size of a context");
        in_cores(&size(bad), &why);
    }
    // The answer to the first question comes late.
    for wait in [0, 50, 27_000, 28_000] {
        passed(&pmu(|pmu| {
            pmu.late = Some((wait, 1));
            pmu.size.0 = 40_000;
        }));
    }
}

#[test]
fn a_fast_clock_switches_the_board_off() {
    let later = |at, rate| with(|chip| chip.gpc_rate_later = Some((at, rate)));
    passed(&later(1, 408_000_000));
    for rate in [408_000_001, 918_000_000, 0] {
        let why = format!("the GPC 0 clock runs at {rate} Hz, wanted 1 to 408000000 Hz");
        in_cores(&later(1, rate), &why);
        in_watch(&later(30 * SECOND, rate), &why, UNKNOWN);
    }
    let result = with(|chip| {
        chip.gpc_rate_later = Some((0, 500_000_000));
    });
    no_start(&result, "the GPC 0 clock runs at 500000000 Hz");
    // No answer about another one is only told.
    let result = go(|board| {
        let treated = (22, 1 << 24 | 31, Treatment::Refuse(-22));
        board.chip.borrow_mut().treatments.push(treated);
    });
    passed_with(&result, "memory 0 Hz");
}

/// Pages from the region's start: three of step 3, 68 of step 4, then ours.
fn our_pages() -> (u64, u64) {
    let (board, _) = go(|_| {});
    let events = step_5(&board);
    let told = events.iter().find_map(|event| match event {
        Said(line) => line.strip_prefix("memory for the PMU: start values "),
        _ => None,
    });
    let told = told.unwrap().split(',').next().unwrap();
    let told = u64::from_str_radix(&told[2..], 16).unwrap();
    (told, told % (2 << 20))
}

#[test]
fn what_the_programs_write_to_our_memory_is_found() {
    let first = our_pages().1;
    let page = |number: u64| first + number * 4096;
    let write = |place: u64| pmu(|pmu| pmu.writes.push(place));
    // Told, but no failure: the program's own memory. The start values, a
    // queue that we do not use, the last part of the surface, the trace, the
    // instance block.
    for place in [
        page(0) + 200,
        page(3) + 0x200,
        page(3) + 0x81ff,
        page(3) + 0x9200,
        page(3) + 0x1_0610,
        page(258) + 5,
        page(259),
        page(263) + 0x200,
    ] {
        let note = "NOTE: a part of the PMU's memory that we do not use has changed, first in its ";
        passed_with(&write(place), note);
    }
    // Places that it may use.
    for place in [page(3), page(3) + 0x1ff, page(3) + 0x1_0608] {
        let result = write(place);
        passed(&result);
        has_not(&result.0, "NOTE: a part of");
    }
    let not_right = "the memory of the PMU's program is not right: its ";
    let failed_after = |place, why: &str, end| {
        failed(
            &write(place),
            &format!("with FECS and GPCCS: {why}"),
            end,
            1,
        );
    };
    // The dump and the page tables.
    for (place, what) in [
        (page(1), "crash dump, byte 0x0"),
        (page(2) + 4095, "crash dump, byte 0x1fff"),
        (page(264), "page tables: "),
        (page(268) + 8, "page tables: "),
    ] {
        failed_after(place, &format!("{not_right}{what}"), UNKNOWN);
    }
    let result = write(page(1));
    has(&result.0, "the PMU's crash dump: 1 bytes not zero");
    has(&result.0, "crash dump: 01000000 00000000");
    // Behind it, and in the guards.
    let rest = "memory that nobody was given has changed, first at 0x";
    failed_after(page(269), rest, STRAY);
    failed_after(page(269) + (4 << 20) - 1, rest, STRAY);
    failed_after(64 << 20, "a guard band has changed, first at 0x", STRAY);
}

/// A write to a place that it may not use and one beside its memory: the
/// second counts more, and both are told.
#[test]
fn two_wrong_writes_are_both_told() {
    let first = our_pages().1;
    let result = pmu(|pmu| pmu.writes.extend([first + 4096, 64 << 20]));
    in_cores_with(&result, "a guard band has changed, first at 0x", STRAY);
    has(
        &result.0,
        "also: the memory of the PMU's program is not right: its crash dump, byte 0x0",
    );
}

/// A program that writes beside its memory a while after its start. The GPU
/// keeps it in its cache until it is told to bring it out.
#[test]
fn a_late_stray_write_is_found_within_ten_seconds() {
    let behind = our_pages().1 + 269 * 4096;
    for (place, why) in [
        (64 << 20, "a guard band has changed, first at 0x"),
        (
            behind,
            "memory that nobody was given has changed, first at 0x",
        ),
    ] {
        let result = pmu(|pmu| pmu.late_writes.push((15 * SECOND, place)));
        in_watch(&result, why, STRAY);
        has(&result.0, "watched for 10 of 120 s");
        has_not(&result.0, "watched for 20 of 120 s");
    }
}

/// The flushes of step 5 have gone well, and the next one never ends. Without it nobody knows what was written.
#[test]
fn a_flush_that_does_not_end_in_the_watch() {
    let result = with(|chip| chip.gsp.as_mut().unwrap().flush_busy_later = Some((5, u32::MAX)));
    in_watch(
        &result,
        "memory flush at 0x070000 did not get there in time",
        NOT_WRITTEN,
    );
    has(&result.0, "guards and image NOT KNOWN");
}

/// Its errors, its log and its core are seen only while it is open.
#[test]
fn the_watch_must_see_the_pmu() {
    let gone = "for 3000 ms the PMU was closed or gave only error answers";
    for from in [
        3 * SECOND,
        60 * SECOND,
        119 * SECOND,
        120 * SECOND + 500_000,
    ] {
        in_watch(&pmu(|pmu| pmu.closed.push((from, EVER))), gone, UNKNOWN);
        in_watch(&pmu(|pmu| pmu.silent_from = from), gone, UNKNOWN);
    }
    // Not when it opens in time, also around the end. The watch began about a
    // second after the start.
    for from in [3 * SECOND, 60 * SECOND, 120 * SECOND] {
        passed(&pmu(|pmu| pmu.closed.push((from, from + 2_900_000))));
    }
    // It must be open at the end.
    let result = pmu(|pmu| pmu.closed.push((120 * SECOND, 122 * SECOND + 900_000)));
    passed(&result);
    assert!(text(&result.0).contains("watched for 121 of 120 s"));
    // And it has the time between one round and the next.
    passed(&pmu(|pmu| {
        for second in 3..118 {
            let from = second * SECOND;
            pmu.closed.push((from, from + 900_000));
        }
    }));
}

/// It ends some time, whatever takes so long.
#[test]
fn the_watch_takes_150_seconds_at_most() {
    let begins = go(|_| {}).0.boundaries.last().copied().unwrap() - 60 * SECOND;
    let (board, end) = go(|board| {
        board.boundary_slow_from = begins;
        board.boundary_takes = 8 * SECOND;
    });
    assert_eq!(end, UNKNOWN);
    has(
        &board,
        "in the watch after it: it took longer than 150000 ms",
    );
}

#[test]
fn messages_in_the_watch() {
    let message = |bytes| pmu(|pmu| pmu.late_messages.push((50 * SECOND, bytes)));
    passed_with(
        &message([0x13, 8, 4, 0]),
        "PMU says: (event of unit 0x13, 8 bytes)",
    );
    in_watch(
        &message([0x0a, 44, 0, 2]),
        &format!("{INIT}not an answer to us"),
        UNKNOWN,
    );
}

/// Nobody has seen what is normal, so a change is told and is no failure.
#[test]
fn a_change_of_the_cores_is_told_loudly() {
    let cores = [
        (0x40_9100, 0x10, "FECS core"),
        (0x41_a100, 0x10, "GPCCS core"),
        (0x40_0100, 0x8000_0000, "graphics engine interrupts"),
        (0x40_9818, 0x21, "FECS error word"),
    ];
    let changed = "NOTE: CHANGED IN THE WATCH: ";
    for (offset, value, name) in cores {
        let result = pmu(|pmu| pmu.later.push((30 * SECOND, offset, value)));
        passed_with(
            &result,
            &format!("{changed}{name} at {offset:#08x} reads {value:#x}, and 0x0 before"),
        );
        has(
            &result.0,
            "NOTE: 1 times something CHANGED IN THE WATCH, see above",
        );
        let halted = matches!(offset, 0x40_9100 | 0x41_a100);
        let text = text(&result.0);
        assert_eq!(text.contains("IT HAS HALTED"), halted);
        assert_eq!(text.matches(changed).count(), 1);
        // As it is from the start, it is only shown.
        let result = pmu(|pmu| pmu.later.push((0, offset, value)));
        if offset != 0x40_9818 {
            passed(&result);
            has(&result.0, &format!("{value:#x}"));
        }
        has_not(&result.0, changed);
    }
    has_not(&go(|_| {}).0, changed);
}

/// A core that sleeps and wakes is told once, and a halt after that as well.
#[test]
fn a_bit_that_goes_to_and_fro_does_not_fill_the_log() {
    let result = pmu(|pmu| {
        for second in 5..100u64 {
            let value = if second < 90 {
                0x20 * (second as u32 % 2)
            } else {
                0x10
            };
            pmu.later.push((second * SECOND, 0x40_9100, value));
        }
    });
    passed(&result);
    let all = text(&result.0);
    assert_eq!(all.matches("CHANGED IN THE WATCH: ").count(), 2);
    has(&result.0, "reads 0x20, and 0x0 before\n");
    has(&result.0, "reads 0x10, and 0x20 before. IT HAS HALTED");
    has(&result.0, "NOTE: 2 times something CHANGED");
}

#[test]
fn the_cores_are_read_once_a_second() {
    let result = go(|_| {});
    passed(&result);
    let events = step_5(&result.0);
    for offset in [0x40_9100, 0x41_a100, 0x40_0100] {
        let reads = events.iter().filter(|e| **e == Read(offset)).count();
        assert!((100..=125).contains(&reads), "{offset:#x}: {reads}");
    }
}

/// On the board 0x10a168, 0x10a16c, 0x409168, 0x40916c, 0x41a168 and 0x41a16c
/// never answer, also while the PMU is open. A pass must not depend on them,
/// so nothing reads them. And if another one never answers, the log names it.
#[test]
fn registers_that_never_answer() {
    const NEVER: [u32; 6] = [
        0x10_a168, 0x10_a16c, 0x40_9168, 0x40_916c, 0x41_a168, 0x41_a16c,
    ];
    for result in [go(|_| {}), pmu(|pmu| pmu.fecs = vec![(500, 2)])] {
        for event in step_5(&result.0) {
            assert!(!matches!(event, Read(offset) if NEVER.contains(&offset)));
        }
    }
    let result = with(|chip| chip.values.push((0x10_a6b0, 0xbadf_5720)));
    failed(
        &result,
        "with FECS and GPCCS: the PMU, open at the end did not come in 3000 ms",
        UNKNOWN,
        1,
    );
    has(
        &result.0,
        "NOTE: the last error answer meanwhile was 0xbadf5720, from memory errors of the PMU at \
         0x10a6b0",
    );
}

/// Some of these registers were never read on this board.
#[test]
fn a_core_register_that_does_not_answer_is_not_asked_again() {
    for (offset, flags) in [
        (0x41_a100, [0, 1, 0]),
        (0x41_a100, [0x100, 0, 0]),
        (0x40_0100, [0, 0, 4]),
        (0x40_0100, [0x100, 1, 4]),
        (0x41_a100, [0; 3]),
    ] {
        let result = with(|chip| {
            chip.values.push((offset, 0xbadf_1201));
            chip.flags_at = Some((offset, flags));
        });
        passed_with(
            &result,
            &format!("at {offset:#08x} does not answer, it reads 0xbadf1201. Not asked again"),
        );
        let events = step_5(&result.0);
        let reads = events.iter().filter(|e| **e == Read(offset)).count();
        assert_eq!(reads, 1, "{offset:#x}");
        assert_eq!(result.0.chip.borrow().flags, [0; 3]);
        has_not(&result.0, "CHANGED IN THE WATCH");
    }
    // It answers at first.
    let later = (30 * SECOND, 0x41_a100, 0xbadf_1201);
    let result = pmu(|pmu| pmu.later.push(later));
    passed_with(&result, "GPCCS core at 0x41a100 does not answer");
    has(&result.0, "CHANGED IN THE WATCH: GPCCS core");
    // A flag without an error answer is not ours.
    let not_ours = "the GPU refused an access or had an error";
    let result = with(|chip| chip.flags_at = Some((0x41_a100, [0, 1, 0])));
    in_watch(&result, not_ours, UNKNOWN);
    // Nor is one that was there before our read got such an answer.
    let result = pmu(|pmu| {
        pmu.flags_later = Some((29 * SECOND, [0x100, 0, 0]));
        pmu.later.push((29 * SECOND + 1, 0x41_a100, 0xbadf_1201));
    });
    in_watch(&result, not_ours, UNKNOWN);
}

#[test]
fn without_the_flush_nothing_is_known() {
    // Four of step 4's after its start, and the last of these is for ever.
    let result = with(|chip| chip.gsp.as_mut().unwrap().flush_busy_later = Some((2, u32::MAX)));
    let why = "with FECS and GPCCS: memory flush at 0x070000 did not get there in time";
    failed(&result, why, NOT_WRITTEN, 1);
    has(&result.0, "guards and image NOT KNOWN");
}

#[test]
fn it_stops_when_told() {
    let begins = {
        let (board, _) = go(|_| {});
        let chip = board.chip.borrow();
        let start = board
            .events()
            .into_iter()
            .filter(|e| matches!(e, Read(_) | Wrote(..)))
            .position(|e| e == START);
        chip.times[start.unwrap()]
    };
    let reason = Reason::TooHot;
    let stop = |at| go(|board| board.stop_at = Some((at, reason)));
    let why = format!("told to stop: {reason}");
    no_start(&stop(begins - 200_000), &why);
    after_start(&stop(begins + 20_000), &why);
    in_commands(&stop(begins + 300_000), &why);
    in_cores(&stop(begins + 820_000), &why);
    in_watch(&stop(begins + 40 * SECOND), &why, UNKNOWN);
}

#[test]
fn the_step_takes_ten_seconds_at_most() {
    // Everything as slow as it may be.
    let result = pmu(|pmu| {
        pmu.boot.0 = 950_000;
        pmu.opens = 3_800_000;
        pmu.init_at = 6_600_000;
        for reply in &mut pmu.replies {
            reply.answered = 2_800_000;
        }
    });
    in_commands(&result, "it took longer than 10000 ms");
}

#[test]
fn there_is_no_second_start() {
    lend(|region| {
        let mut board = Orin::with_programs(region, files());
        assert_eq!(run(&mut board, 5), End::CutThePower);
        let mut region = board.region.take().unwrap();
        assert!(region.take_pmu_start().is_none());
        // ACR's start is gone as well, so step 5 is never reached again.
        assert!(region.take_start().is_none());
    });
}

#[test]
fn the_report_has_all_of_it() {
    let result = pmu(|pmu| pmu.fecs = vec![(500, 2)]);
    let events = step_5(&result.0);
    let first = |e: &Event| matches!(e, Said(line) if line.starts_with("Step 5 has failed"));
    let from = events.iter().position(first).unwrap();
    let mut read = Vec::new();
    for event in &events[from..] {
        match event {
            Wrote(0x7_0000, _) => break,
            // The question whether it is open comes before each register.
            Read(offset) if *offset != 0x10_a0f4 && *offset != 0x10_a1c4 => read.push(*offset),
            _ => {}
        }
    }
    let mut wanted = vec![
        0x12_21fc, 0x12_41fc, 0x12_0058, 0x12_005c, 0x1100, 0x10_b65c, 0x10_b388, 0x10_a7b0,
        0x10_a988, 0x10_a990, 0x10_a7a0, 0x10_a7a4, 0x10_a7a8, 0x10_a7ac, 0x10_a3c0, 0x10_a008,
        0x10_b528, 0x10_b52c, 0x10_a804, 0x10_a824, 0x10_a4c8, 0x10_a4cc, 0x10_a81c, 0x10_a83c,
        0x10_a480, 0x10_a6b0,
    ];
    let mut rows = |first: u32, count: u32| wanted.extend((0..count).map(|i| first + 4 * i));
    rows(0x10_a450, 12);
    rows(0x10_a5c0, 4);
    rows(0x10_a81c, 1);
    rows(0x40_9100, 1);
    rows(0x40_9280, 4);
    rows(0x40_9800, 18);
    rows(0x40_98c0, 6);
    rows(0x40_9b00, 1);
    rows(0x41_a100, 1);
    rows(0x50_2800, 18);
    rows(0x50_28c0, 6);
    wanted.extend([
        0x40_9c18, 0x40_9400, 0x40_9420, 0x40_914c, 0x41_a14c, 0x40_0100, 0x40_0700, 0x10_0e4c,
        0x10_0e50, 0x10_0e54, 0x10_0e58, 0x10_0e5c, 0x10_0e60,
    ]);
    assert_eq!(read, wanted);
    // Each group was announced.
    let mut group = String::new();
    for event in &events[from..] {
        match event {
            Announced(line) => group = line.clone(),
            Read(0x40_9100) => assert!(group.starts_with("read FECS, from 0x409100")),
            Read(0x40_9c18) => assert!(group.starts_with("read more of FECS")),
            _ => {}
        }
    }
    // Six values on a line, each line with its first address.
    let zeros = " 0x0".repeat(5);
    has(
        &result.0,
        &format!("\n0x409800 FECS mailboxes: 0x2{zeros}\n"),
    );
    has(
        &result.0,
        &format!("\n0x409818 FECS mailboxes: 0x0{zeros}\n"),
    );
    has(
        &result.0,
        &format!("\n0x502830 GPCCS mailboxes: 0x0{zeros}\n"),
    );
    // Bytes of a dump only if there are some.
    has(&result.0, "the PMU's crash dump: 0 bytes not zero");
    has_not(&result.0, "crash dump: 0000");
    has(&result.0, "last command: 01000000");
}

/// Of the PMU's memory, each byte that we write or leave zero counts.
#[test]
fn every_byte_of_the_pmus_memory_is_looked_at() {
    lend(|mut region| {
        let (pieces, tables) = build(&mut region).unwrap();
        let addresses = pieces.each().map(|piece| (piece.address(), piece.length()));
        let walked = WalkedPmu::check(pieces, tables, |_| {}).unwrap();
        assert_eq!(walked.told(), addresses[0].0 + (0x8060_0000 << 32));
        assert_eq!(walked.after(), Default::default());
        let tables = walked.tables();
        for (number, (start, length)) in addresses
            .into_iter()
            .chain([(tables.start(), tables.length())])
            .enumerate()
        {
            // All of the small ones, and of the surface what has a meaning.
            let large = length > 0x8000;
            let places = (0..length).filter(|at| {
                !large || at % 509 == 0 || (0x1_05f0..0x1_0620).contains(at) || *at == length - 1
            });
            for at in places {
                let byte = (start + at) as *mut u8;
                // SAFETY: in a piece of the lent region.
                let flip = |bits: u8| unsafe { byte.write_volatile(byte.read_volatile() ^ bits) };
                for bits in [1, 0x80] {
                    flip(bits);
                    assert!(!walked.is_as_built(number), "piece {number}, byte {at:#x}");
                    flip(bits);
                }
            }
        }
        assert!((0..6).all(|number| walked.is_as_built(number)));
        // The queues have 16 places.
        let places = |slot| [walked.read_command(slot), walked.read_message(slot)];
        assert_eq!(places(15), [Some([0; 64]); 2]);
        assert_eq!(places(16), [None; 2]);
    });
}

/// The page tables, compared with those that were worked out by hand.
#[test]
fn the_page_tables_are_those_of_the_plan() {
    lend(|mut region| {
        let (pieces, tables) = build(&mut region).unwrap();
        let surface = pieces.surface.address();
        let trace = pieces.trace.address();
        let root = {
            let walked = WalkedPmu::check(pieces, tables, |_| {}).unwrap();
            walked.root()
        };
        // Bits 1 and 2: memory beside the CPU's caches. 3: volatile. 0: valid.
        let entry = |address: u64, low: u64| address >> 12 << 8 | low;
        let mut wanted = vec![0u64; 5 * 512];
        for level in 0..3 {
            wanted[level * 512] = entry(root + (level as u64 + 1) * 4096, 14);
        }
        // Entries of 16 bytes here. The second one, its upper half.
        wanted[3 * 512 + 3] = entry(root + 4 * 4096, 14);
        for page in 0..256 {
            wanted[4 * 512 + page] = entry(surface + page as u64 * 4096, 15);
        }
        for page in 0..4 {
            wanted[4 * 512 + 0x110 + page] = entry(trace + page as u64 * 4096, 15);
        }
        for (number, wanted) in wanted.iter().enumerate() {
            // SAFETY: in the five pages of the lent region.
            let entry = unsafe { (root as *const u64).add(number).read_volatile() };
            assert_eq!(entry, *wanted, "entry {number}");
        }
    });
}

#[test]
fn step_5_may_touch_only_its_own_list() {
    let writes = [
        0x17_e2b4, 0x10_0c80, 0x10_0800, 0x4c20, 0x10_0cbc, 0x50_01d0, 0x50_4608, 0x50_4e08,
        0x50_5608, 0x50_5e08, 0x50_0c10, 0x50_0c14, 0x50_0c18, 0x50_0c1c, 0x7_0000, 0x7_0010,
        0x10_a004, 0x10_a1c0, 0x10_a83c, 0x10_a804, 0x10_a4cc, 0x41_a130, 0x40_9130, 0x40_9800,
        0x40_9804, 0x40_9818, 0x40_9b00, 0x40_9500, 0x40_9504, 0x12_004c, 0x1100,
    ];
    // Written only in a form of their own.
    let special = [0x10_0cb8, 0x10_a040, 0x10_a044, 0x10_b388];
    let mut found = Vec::new();
    for register in regs::STEP_5 {
        for row in (0..32).map_while(|index| register.row(index)) {
            if row.may_write(0) {
                found.push(row.offset());
            } else if !row.may_read() || special.contains(&row.offset()) {
                assert!(special.contains(&row.offset()), "{:#x}", row.offset());
            }
        }
    }
    found.sort_unstable();
    let mut wanted = writes.to_vec();
    wanted.sort_unstable();
    assert_eq!(found, wanted);
    for never in regs::STEP_5 {
        let offset = never.offset();
        assert!(!(0x11_0000..0x11_2000).contains(&offset), "the GSP");
        assert!(![0x10_b668, 0x10_a800].contains(&offset));
    }
}

/// The compiler lets no other command be made: this is the whole of it.
#[test]
fn nothing_else_is_written_whatever_goes_wrong() {
    let allowed: Vec<u32> = regs::STEP_5
        .iter()
        .flat_map(|register| (0..32).map_while(|index| register.row(index)))
        .map(|register| register.offset())
        .collect();
    for change in [
        |pmu: &mut Pmu| pmu.fecs.clear(),
        |pmu: &mut Pmu| pmu.opens = EVER,
        |pmu: &mut Pmu| pmu.replies[1].answered = EVER,
    ] {
        for event in step_5(&pmu(change).0) {
            if let Read(offset) | Wrote(offset, _) = event {
                assert!(allowed.contains(&offset), "{offset:#x}");
            }
        }
    }
}
