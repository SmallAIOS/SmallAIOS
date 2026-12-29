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
use super::steps::{ask_for_power_cut, run, Board, End};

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
    has(board, "watched for 120 of 120 s: guard bands unchanged");
    assert!(text(board).ends_with("guard bands unchanged") || text(board).contains("NOTE"));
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
    let part = "with FECS and GPCCS";
    failed(result, &format!("{part}: {why}"), UNKNOWN, 1);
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
        // After the watch.
        flush(0x7_0000),
        flush(0x7_0010),
        flush(0x7_0000),
    ];
    assert_eq!(writes, wanted);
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
        "PMU: memory errors 0x0, access outside 0x0 0x0",
        "the 4 MiB behind the PMU's memory are unchanged",
        "GPU step 5 of 5 done",
        "Now the GPU is watched for 120 s. Do not cut the power yet",
        "PMU boot ROM 0x3, FECS ready word 0x7d500, error word 0x0",
        "watched for 10 of 120 s: guard bands unchanged",
        "watched for 120 of 120 s: guard bands unchanged",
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
        ask_for_power_cut(&mut board);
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
/// we had in hand comes again.
#[test]
fn a_door_that_closes_in_our_face_does_no_harm() {
    let good = go(|_| {});
    let log = |board: &Orin| -> Vec<String> {
        let all = text(board);
        let lines = all.lines().filter(|line| line.starts_with("PMU says"));
        lines.map(String::from).collect()
    };
    let reads = |board: &Orin| {
        let events = step_5(board);
        let start = events.iter().position(|e| *e == START).unwrap();
        let end = |e: &Event| matches!(e, Said(line) if line.starts_with("GPU step 5 of 5"));
        let end = events.iter().position(end).unwrap();
        let read = |e: &&Event| matches!(e, Read(0x10_a000..0x10_c000));
        let before = events[..start].iter().filter(read).count();
        before..before + events[start..end].iter().filter(read).count()
    };
    // Each read of the PMU's in turn is refused, as if it had just closed.
    let all = reads(&good.0);
    assert!(all.len() > 200);
    for number in all.step_by(3) {
        let result = pmu(|pmu| pmu.refuse_read = Some(number));
        let board = &result.0;
        passed(&result);
        assert_eq!(log(board), log(&good.0), "read {number}");
        assert_eq!(board.chip.borrow().flags, [0; 3]);
    }
}

#[test]
fn a_refusal_that_is_not_ours_ends_it() {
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

fn ended_line(text: &[u8]) -> Vec<u8> {
    [text, &[0]].concat()
}

#[test]
fn the_log_is_read_in_time() {
    // Around the end of the ring, at every place in a word.
    for log_from in 0x3f0 - 70..0x3f0 {
        passed(&pmu(|pmu| pmu.log_from = log_from));
    }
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
        0x10_a480, 0x10_a6b0, 0x10_a168, 0x10_a16c,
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
        0x40_9c18, 0x40_9400, 0x40_9420, 0x40_9168, 0x40_916c, 0x40_914c, 0x41_a168, 0x41_a16c,
        0x41_a14c, 0x40_0100, 0x40_0700, 0x10_0e4c, 0x10_0e50, 0x10_0e54, 0x10_0e58, 0x10_0e5c,
        0x10_0e60,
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
    has(&result.0, "0x40980");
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
            if row.may_write() {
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
