// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step 4 on the simulated board, with invented files.

extern crate std;

use alloc::{format, string::String, vec, vec::Vec};
use std::sync::OnceLock;

use smallaios_kernel::work_gate::Reason;

use super::access::{Powered, Window};
use super::acr_files::tests::StandIns;
use super::acr_simulator::Gsp;
use super::netlist::Netlist;
use super::region::{self, tests::lend};
use super::regs;
use super::simulator::Event::{self, Announced, Cleaned, Flushed, Read, Said, Wrote};
use super::simulator::{Chip, Orin, SECOND};
use super::steps::{run, Board, End, Failure, Going};

const STRAY: End = End::SwitchOff("a write outside the GPU's memory");
const UNKNOWN: End = End::SwitchOff("a GPU step failed after it had changed the GPU");
const NOT_WRITTEN: End = End::SwitchOff("a GPU step failed, and what the GPU wrote is not known");
const EVER: u32 = u32::MAX;
const START: Event = Wrote(0x11_1388, 1);
const FLAGS: [Event; 5] = [
    Read(0x12_21fc),
    Read(0x12_41fc),
    Read(0x12_0058),
    Read(0x12_005c),
    Read(0x1100),
];

type Files = Vec<(&'static str, &'static [u8])>;

pub(super) fn files() -> &'static Files {
    static FILES: OnceLock<Files> = OnceLock::new();
    FILES.get_or_init(|| StandIns::new().forever())
}

/// A run with a limit of 4, and something to do with the board afterwards.
fn go_and(change: impl FnOnce(&mut Orin), then: impl FnOnce(&mut Orin)) -> (Orin, End) {
    lend(|region| {
        let mut board = Orin::with_files(region, files());
        change(&mut board);
        let end = run(&mut board, 4);
        then(&mut board);
        board.region = None;
        (board, end)
    })
}

fn go(change: impl FnOnce(&mut Orin)) -> (Orin, End) {
    go_and(change, |_| {})
}

fn with(change: impl FnOnce(&mut Chip)) -> (Orin, End) {
    go(|board| change(&mut board.chip.borrow_mut()))
}

fn gsp(change: impl FnOnce(&mut Gsp)) -> (Orin, End) {
    with(|chip| change(chip.gsp.as_mut().unwrap()))
}

fn value(offset: u32, value: u32) -> (Orin, End) {
    with(|chip| chip.values.push((offset, value)))
}

fn has(board: &Orin, text: &str) {
    let all = board.text();
    assert!(all.contains(text), "no '{text}' in:\n{}", step_text(&all));
}

fn has_not(board: &Orin, text: &str) {
    let all = board.text();
    assert!(!all.contains(text), "'{text}' in:\n{}", step_text(&all));
}

fn step_text(all: &str) -> &str {
    &all[all.find("GPU step 4: ").unwrap_or(0)..]
}

/// Everything from the first line of step 4 on.
fn step_4(board: &Orin) -> Vec<Event> {
    let events = board.events();
    let first = |e: &Event| matches!(e, Said(line) if line.starts_with("GPU step 4: "));
    let start = events.iter().position(first).expect("no step 4");
    events[start..].to_vec()
}

fn is_access(event: &Event) -> bool {
    matches!(event, Read(_) | Wrote(..))
}

fn accesses(board: &Orin) -> Vec<Event> {
    step_4(board).into_iter().filter(is_access).collect()
}

fn starts(board: &Orin) -> u32 {
    let starts = board.chip.borrow().gsp.as_ref().unwrap().starts;
    let written = step_4(board).iter().filter(|e| **e == START).count();
    assert_eq!(starts as usize, written);
    starts
}

fn passed((board, end): &(Orin, End)) {
    assert_eq!(*end, End::RunOn, "{}", step_text(&board.text()));
    assert!(board.text().ends_with(
        "the 4 MiB behind the image are unchanged\nguard bands unchanged\nGPU step 4 of 4 done"
    ));
    assert_eq!(starts(board), 1);
}

/// Step 4 failed with these words, after so many starts, told all it could,
/// and the board switches itself off.
fn failed((board, end): &(Orin, End), why: &str, wanted: End, count: u32) {
    has(board, &format!("Step 4 has failed: {why}"));
    has(board, &format!("GPU step 4 of 4 FAILED: {why}"));
    assert_eq!(*end, wanted);
    assert_eq!(starts(board), count, "{}", step_text(&board.text()));
    report(board);
    let text = board.text();
    let last = text.lines().last().unwrap();
    assert!(last.ends_with("STILL ON appears: CUT THE POWER AT ONCE"));
    assert_eq!(board.events().last(), Some(&Flushed));
    // Three flushes after the start, and none without one.
    let flush = |e: &Event| matches!(e, Wrote(0x7_0000 | 0x7_0010, 1));
    let events = step_4(board);
    let after = events.iter().skip_while(|e| **e != START);
    let flushes = after.filter(|e| flush(e)).count();
    if wanted == NOT_WRITTEN {
        assert!((1..=3).contains(&flushes));
        has(board, "guards and image NOT KNOWN");
        assert!(!step_text(&text).contains("unchanged"));
    } else {
        assert_eq!(flushes, 3 * count as usize);
        if wanted == UNKNOWN {
            assert!(step_text(&text).contains("guard bands unchanged"));
        }
    }
}

/// Failed before the start, and after it.
fn no_start(result: &(Orin, End), why: &str) {
    failed(result, why, UNKNOWN, 0);
    has_not(&result.0, "NVIDIA's licence");
}

fn after_start(result: &(Orin, End), why: &str) {
    failed(result, why, UNKNOWN, 1);
}

/// The report after a failure has every register, whatever they read, and only
/// reads.
fn report(board: &Orin) {
    let events = step_4(board);
    let first = |e: &Event| matches!(e, Said(line) if line.starts_with("Step 4 has failed"));
    let from = events.iter().position(first).unwrap();
    let end = |e: &Event| matches!(e, Wrote(..));
    let mut read = Vec::new();
    for event in &events[from..] {
        if end(event) {
            break;
        }
        if let Read(offset) = event {
            read.push(*offset);
        }
    }
    read.retain(|offset| *offset != 0x11_1668);
    assert_eq!(
        read,
        [
            0x11_1388, 0x11_165c, 0x11_00f4, 0x11_0040, 0x11_0044, 0x11_0878, 0x10_a7b0, 0x10_a988,
            0x10_a990, 0x10_b388, 0x10_b65c, 0x11_0008, 0x11_0168, 0x11_016c, 0x11_1528, 0x11_152c,
            0x11_0600, 0x11_0604, 0x11_0608, 0x11_060c, 0x11_0610, 0x12_21fc, 0x12_41fc, 0x12_0058,
            0x12_005c, 0x1100, 0x12_2120, 0x12_212c, 0x12_4120, 0x12_412c, 0x10_0e4c, 0x10_0e50,
            0x10_0e54, 0x10_0e58, 0x10_0e5c, 0x10_0e60, 0x17_e39c, 0x200, 0xcc8c,
        ]
    );
}

fn words(name: &str) -> Vec<u32> {
    let (_, file) = files().iter().find(|(n, _)| n.contains(name)).unwrap();
    let words = file.chunks(4);
    words
        .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
        .collect()
}

/// All that step 4 does to the GPU, in order. A change here changes what
/// happens on the board.
#[test]
fn a_good_run_does_exactly_this() {
    let result = go(|_| {});
    passed(&result);
    let board = result.0;
    let reads = |offsets: &[u32]| -> Vec<Event> { offsets.iter().map(|o| Read(*o)).collect() };
    let flush = |offset| [Wrote(offset, 1), Read(offset), Read(offset), Read(offset)];
    let base = {
        // The region begins with the three pages of step 3.
        let cleaned = step_4(&board).into_iter().find_map(|e| match e {
            Cleaned(start, _) => Some(start),
            _ => None,
        });
        cleaned.unwrap() - 3 * 4096
    };
    let descriptor = base + (3 + 66 + 1) * 4096;

    let mut wanted = reads(&[
        0x1f_a81c, 0x1f_a820, 0x82_0afc, 0x82_0b1c, 0x10_a3c0, 0x10_a0f4, 0x10_b388, 0x10_b65c,
        0x10_a7b0, 0x11_00f4, 0x11_1388, 0x11_165c,
    ]);
    wanted.extend(FLAGS);
    wanted.extend(flush(0x7_0000));
    wanted.extend(flush(0x7_0000));
    wanted.extend([Wrote(0x11_03c0, 1), Wrote(0x11_03c0, 0)]);
    // Two without an answer, three while it clears its memories, and done.
    wanted.extend(reads(&[0x11_00f4; 6]));
    wanted.extend(reads(&[
        0x11_00f4, 0x11_1388, 0x11_165c, 0x11_0878, 0x11_0108,
    ]));
    wanted.extend(FLAGS);
    wanted.extend([
        Wrote(0x11_0040, descriptor as u32),
        Wrote(0x11_0044, (descriptor >> 32) as u32),
        Read(0x11_0040),
        Read(0x11_0044),
        Wrote(0x11_1668, 0x11),
        Wrote(0x11_0180, 0x1100_0000),
    ]);
    let load = |name, port| words(name).into_iter().map(move |word| Wrote(port, word));
    wanted.extend(load(".text.", 0x11_0184));
    wanted.push(Wrote(0x11_01c0, 0x100_0000));
    wanted.extend(load(".data.", 0x11_01c4));
    wanted.push(Read(0x11_01c0));
    // The last 2 KiB of 64.
    wanted.push(Wrote(0x11_01c0, 0x100_f800));
    wanted.extend(load(".manifest.", 0x11_01c4));
    wanted.push(Read(0x11_01c0));
    wanted.extend(FLAGS);
    wanted.push(START);
    wanted.extend(reads(&[0x11_165c; 5]));
    wanted.extend(reads(&[0x11_1388; 6]));
    wanted.extend(FLAGS);
    wanted.extend(reads(&[
        0x11_0040, 0x11_0044, 0x11_0878, 0x10_a7b0, 0x11_00f4, 0x10_b388, 0x10_b65c, 0x10_a0f4,
        0x11_0600, 0x11_0604, 0x11_0608, 0x11_060c, 0x11_0610,
    ]));
    wanted.extend(FLAGS);
    for offset in [0x7_0000, 0x7_0010, 0x7_0000] {
        wanted.extend(flush(offset));
    }
    let got = accesses(&board);
    let different = got.iter().zip(&wanted).position(|(a, b)| a != b);
    assert_eq!(
        different,
        None,
        "{:?}",
        different.map(|i| (&got[i], &wanted[i]))
    );
    assert_eq!(got.len(), wanted.len());

    // Cleaned before the first write: the three pieces, and what lies behind.
    let behind = descriptor + 4096;
    let ranges = [
        (base + 3 * 4096, 66 * 4096),
        (descriptor - 4096, 4096),
        (descriptor, 4096),
        (behind, 4 << 20),
    ];
    let cleaned = |events: &[Event]| -> Vec<(u64, u64)> {
        let ranges = events.iter().filter_map(|e| match e {
            Cleaned(start, length) => Some((*start, *length)),
            _ => None,
        });
        ranges.collect()
    };
    let events = step_4(&board);
    let write = |e: &Event| matches!(e, Wrote(..));
    let first = events.iter().position(write).unwrap();
    let last = events.iter().rposition(is_access).unwrap();
    assert_eq!(cleaned(&events[..first]), ranges);
    // And all of it again, and the guards, after the last flush.
    assert_eq!(cleaned(&events[first..last]), []);
    assert_eq!(cleaned(&events[last..])[..4], ranges);
    // Those once in the step, and once more after it.
    let after = &cleaned(&events[last..])[4..];
    assert_eq!(after.len(), 4);
    assert_eq!(after[..2], after[2..]);
}

#[test]
fn what_a_good_run_says() {
    let (board, _) = go(|_| {});
    let text = board.text();
    let mut rest = step_text(&text);
    for line in [
        "GPU step 4: NVIDIA's signed loader (ACR), started once. Any failure switches the board off",
        ">> read the protected memory's bounds and two fuses",
        ">> read the PMU, 0x10a3c0, 0x10a0f4",
        "GSP before the reset",
        "10 files ok. Image 266496 bytes at 0x",
        ">> write 0x070000 twice: memory flush",
        ">> reset the GSP with 0x1103c0",
        "GSP state: 0x0 after ",
        ", 2 error answers, first 0xbadf1201, last 0xbadf1201",
        "GSP: 65536 bytes for code, 65536 for data, memory errors 0x0",
        ">> write the GSP's mailboxes 0x110040 and 0x110044, then 0x111668",
        ">> write ACR's code, 28672 bytes, through 0x110180 and 0x110184",
        ">> write ACR's data, 9472 bytes",
        ">> write ACR's manifest, 2048 bytes",
        "ACR is in the GSP, no write was refused",
        "NVIDIA's signed GPU firmware runs next, unmodified, from your own L4T copy and under \
         NVIDIA's licence. Do not pass it on. Do not use this system beside anything more \
         critical, flight control for example",
        ">> start ACR: write 0x111388. From here closed code runs on the GPU",
        "GSP boot ROM result: 0x3 after ",
        "GSP core: 0x10 after ",
        "flags left by ACR: ring 0x0 0x0, bus 0x0",
        "ACR has stopped: mailboxes 0x0 0x",
        "PMU after ACR: core 0x10, boot ROM 0x0, state 0x1a733",
        "0x110600 GSP memory access: 0x00000005, system memory through the CPU's caches, physical",
        ">> write 0x070000, 0x070010 and the first again",
        "our copy of the image is unchanged",
        "the 4 MiB behind the image are unchanged",
        "guard bands unchanged",
        "GPU step 4 of 4 done",
    ] {
        let at = rest.find(line);
        let at = at.unwrap_or_else(|| panic!("no '{line}' from here on:\n{rest}"));
        rest = &rest[at + line.len()..];
    }
    assert_eq!(text.matches("NVIDIA's licence").count(), 1);
    // The line about the start is out before the start.
    let events = step_4(&board);
    let start = events.iter().position(|e| *e == START).unwrap();
    assert!(matches!(&events[start - 2], Announced(line) if line.starts_with("start ACR")));
    assert_eq!(events[start - 1], Flushed);
    // Nothing like that on a lower limit.
    let (board, _) = lend(|region| {
        let mut board = Orin::with_files(region, files());
        let end = run(&mut board, 3);
        board.region = None;
        (board, end)
    });
    has_not(&board, "NVIDIA's licence");
}

/// Every write has a line before it that names its register.
#[test]
fn if_the_chip_stops_at_a_write_the_last_line_names_it() {
    let (board, _) = go(|_| {});
    let mut line = String::new();
    // The bus's acknowledge and the like are not needed in a good run.
    for event in step_4(&board) {
        match event {
            Announced(text) => line = text,
            Wrote(offset, _) => {
                assert!(
                    line.contains(&format!("{offset:#08x}")),
                    "{offset:#x}: {line}"
                );
            }
            _ => {}
        }
    }
}

#[test]
fn error_answers_are_waited_out_and_counted() {
    for answer in [0xbadf_0003, 0xbadf_0013, 0xbad0_0113, EVER] {
        let result = gsp(|gsp| {
            gsp.not_yet = [answer; 2];
            gsp.silent = 50;
        });
        passed(&result);
        has(&result.0, "50 error answers, first 0xbadf1201");
        has(&result.0, &format!("4 error answers, first {answer:#010x}"));
        has(&result.0, &format!("5 error answers, first {answer:#010x}"));
    }
}

#[test]
fn an_error_answer_is_never_a_result() {
    // Their last bits look like 'passed' and 'halted'.
    for answer in [0xbadf_0003, 0xbadf_0013, 0xbad0_0113, EVER] {
        let result = gsp(|gsp| {
            gsp.not_yet[0] = answer;
            gsp.boot = EVER;
        });
        after_start(
            &result,
            "GSP boot ROM result at 0x11165c did not get there in 1000 ms: it gave only error",
        );
        let result = gsp(|gsp| {
            gsp.not_yet[1] = answer;
            gsp.halt = EVER;
        });
        after_start(
            &result,
            "GSP core at 0x111388 did not get there in 3000 ms: it gave only error",
        );
    }
    for register in [0x11_0040, 0x11_0878] {
        for answer in [0xbadf_0000, 0xbad0_0000, EVER] {
            let result = gsp(|gsp| gsp.after.push((register, answer)));
            after_start(
                &result,
                if register == 0x11_0040 {
                    "GSP mail"
                } else {
                    "memory e"
                },
            );
        }
    }
}

#[test]
fn every_wait_has_its_end() {
    let flush = "memory flush at 0x070000 did not get there in time";
    let result = gsp(|gsp| gsp.flush_busy = EVER);
    no_start(&result, flush);
    let looks = flush_looks(&result.0, 0x7_0000);
    assert_eq!(looks.len(), 2000);
    assert!(looks[1999] - looks[0] >= 9995, "{looks:?}");
    let state = "GSP state at 0x1100f4 did not get there in 100 ms: ";
    no_start(
        &gsp(|gsp| gsp.silent = EVER),
        &format!("{state}it gave only"),
    );
    let result = gsp(|gsp| gsp.clearing = EVER);
    no_start(&result, &format!("{state}its last value is 0x1000"));
    let result = gsp(|gsp| gsp.boot = EVER);
    let wanted =
        "GSP boot ROM result at 0x11165c did not get there in 1000 ms: its last value is 0x1. A";
    after_start(&result, wanted);
    let result = gsp(|gsp| gsp.halt = EVER);
    after_start(
        &result,
        "GSP core at 0x111388 did not get there in 3000 ms: its last value is 0x0",
    );
    has(&result.0, "A program that was started may still be running");

    // Running is anything without the bit for halted.
    for value in [0x80, 0x1, 0xffff_ffef] {
        let result = gsp(|gsp| {
            gsp.halt = EVER;
            gsp.not_yet[1] = value;
        });
        let why = format!(
            "GSP core at 0x111388 did not get there in 3000 ms: its last value is {value:#x}"
        );
        after_start(&result, &why);
    }
    for value in [0x90, 0xffff_ffdf] {
        passed(&gsp(|gsp| gsp.stopped = value));
    }

    // While it waits, the temperature monitor gets its turns.
    let looks = &result.0.boundaries;
    let gaps = looks.windows(2).map(|pair| pair[1] - pair[0]);
    assert!(gaps.max().unwrap() < SECOND / 10);
}

/// When the register of a flush was read.
fn flush_looks(board: &Orin, register: u32) -> Vec<u64> {
    let events: Vec<_> = board.events().into_iter().filter(is_access).collect();
    let chip = board.chip.borrow();
    assert_eq!(events.len(), chip.times.len());
    let looks = events.iter().zip(&chip.times);
    let looks = looks.filter(|(event, _)| **event == Read(register));
    looks.map(|(_, time)| *time).collect()
}

/// The value that comes with the very last look counts, and is called late.
#[test]
fn after_the_limit_there_is_one_more_look() {
    let count = |board: &Orin, offset| {
        let events = step_4(board);
        let after = events.iter().skip_while(|e| **e != START);
        let until = after.take_while(|e| !matches!(e, Said(line) if line.contains("LATE")));
        until.filter(|e| **e == Read(offset)).count() as u32
    };
    let (board, _) = gsp(|gsp| gsp.boot = EVER);
    let looks = count(&board, 0x11_165c);
    assert!(looks > 5000);
    let result = gsp(|gsp| gsp.boot = looks - 1);
    passed(&result);
    has(&result.0, "LATE: read once more after the end of the wait");
    after_start(&gsp(|gsp| gsp.boot = looks), "GSP boot ROM result");
    has_not(&gsp(|gsp| gsp.boot = looks - 2).0, "LATE");

    let (board, _) = gsp(|gsp| gsp.halt = EVER);
    let looks = count(&board, 0x11_1388);
    let result = gsp(|gsp| gsp.halt = looks - 1);
    passed(&result);
    has(&result.0, "LATE");
}

#[test]
fn the_boot_roms_answer() {
    let refused = "the boot ROM did not accept the signed loader, result 0x";
    // A new failure ends the wait at once.
    for results in [[0, 2], [0, 0x8002], [0x4002, 0x8002]] {
        let result = gsp(|gsp| gsp.results = results);
        after_start(&result, refused);
        let text = result.0.text();
        let mut lines = text.lines();
        let line = lines.find(|l| l.starts_with("GSP boot ROM result: "));
        let line = line.expect("no line about the boot ROM");
        let (_, rest) = line.split_once(" after ").unwrap();
        let (took, late) = rest.split_once(" us").unwrap();
        assert!(took.parse::<u32>().unwrap() < 100_000 && late.is_empty());
    }
    // More bits than the two change nothing. And what looks like a pass from
    // before the start, but is an error answer, is none.
    passed(&gsp(|gsp| gsp.results = [0, 0x4003]));
    passed(&gsp(|gsp| gsp.results = [0xbadf_0003, 3]));
    // The same word as before the start: only believed at the end.
    let result = gsp(|gsp| gsp.results = [2, 2]);
    after_start(&result, refused);
    has(&result.0, "GSP boot ROM result: 0x2 after 10");
    has(&result.0, "LATE");
    let result = gsp(|gsp| {
        gsp.results = [2, 3];
        gsp.not_yet[0] = 2;
    });
    passed(&result);
    // A pass from before would hide everything.
    let old = "the signed loader: the boot ROM says 'pass' before the start";
    no_start(&gsp(|gsp| gsp.results = [3, 3]), old);
}

#[test]
fn acrs_own_report() {
    for (report, meaning) in [
        (
            [0x0b, 13],
            "0xb: it does not accept the signature of the PMU's program",
        ),
        (
            [0x0b, 2],
            "0xb: it does not accept the signature of FECS's program",
        ),
        (
            [0x0b, 3],
            "0xb: it does not accept the signature of GPCCS's program",
        ),
        (
            [0x0b, 99],
            "0xb: it does not accept the signature of an unknown program, 0x63",
        ),
        ([0x1b, 0], "0x1b: it could not reach a register"),
        ([0x66, 0], "0x66: its time ran out"),
        ([0x84, 0], "0x84: it crashed"),
        ([0x55, 7], "0x55: unknown, about 0x7"),
    ] {
        let result = gsp(|gsp| gsp.report = Some(report));
        after_start(
            &result,
            &format!("the signed loader reports error {meaning}"),
        );
    }
    let result = gsp(|gsp| gsp.report = None);
    after_start(&result, "the signed loader: it stopped without a report");
}

#[test]
fn errors_of_the_gsps_memories_and_the_pmus_bus() {
    for bit in 0..32 {
        let result = gsp(|gsp| gsp.after.push((0x11_0878, 1 << bit)));
        if [8, 9, 11, 12, 13].contains(&bit) {
            let why = format!("memory errors in the GSP, {:#x}, and 0x0 before", 1 << bit);
            after_start(&result, &why);
        } else {
            passed(&result);
        }
        // NVIDIA's driver takes no bit here, known or not.
        let result = gsp(|gsp| gsp.after.push((0x10_a7b0, 1 << bit)));
        let why = format!(
            "the PMU had a bus error, {:#x}, and 0x0 before",
            1u32 << bit
        );
        after_start(&result, &why);
    }
    after_start(
        &value(0x11_0878, 0x100),
        "memory errors in the GSP, 0x100, and 0x100 before",
    );
    // An old one is only told.
    let result = value(0x10_a7b0, 4);
    passed(&result);
    has(&result.0, "bus error 0x4");
    passed(&with(|chip| {
        chip.values.push((0x10_a7b0, 4));
        chip.gsp.as_mut().unwrap().after.push((0x10_a7b0, 4));
    }));
    let result = with(|chip| {
        chip.values.push((0x10_a7b0, 4));
        chip.bad_read = Some((bus_error_read(1), 0x104));
    });
    after_start(&result, "the PMU had a bus error, 0x104, and 0x4 before");
    // No answer: before and after, only after, only before. And then an error
    // after it may be old or new.
    let unknown = "NOTE: whether the PMU had a bus error is not known";
    for result in [
        value(0x10_a7b0, 0xbadf_1100),
        gsp(|gsp| gsp.after.push((0x10_a7b0, 0xbadf_1100))),
        with(|chip| chip.bad_read = Some((bus_error_read(0), 0xbadf_1100))),
        with(|chip| {
            chip.values.push((0x10_a7b0, 4));
            chip.bad_read = Some((bus_error_read(0), 0xbadf_1100));
        }),
    ] {
        passed(&result);
        has(&result.0, unknown);
    }
    has_not(&go(|_| {}).0, unknown);
}

/// Which of all reads in a good run is that of the PMU's bus error, before the
/// start or after it.
fn bus_error_read(which: usize) -> usize {
    let events = go(|_| {}).0.events();
    let reads = events.iter().filter(|e| matches!(e, Read(_)));
    let mut ours = (1..).zip(reads).filter(|(_, e)| **e == Read(0x10_a7b0));
    ours.nth(which).unwrap().0
}

/// Whether ACR starts the PMU's program is not known, so a change is told.
#[test]
fn a_change_of_the_pmu_is_told_after_a_success() {
    let note = "NOTE: THE PMU IS NOT AS BEFORE. NVIDIA's program may be running on it";
    // Its state changes in every good run.
    let good = go(|_| {}).0;
    has(&good, "PMU: reset 0x0, state 0x1b733");
    has_not(&good, note);
    has_not(&gsp(|gsp| gsp.after.push((0x10_a0f4, 0x2000))).0, note);
    for (register, value) in [(0x10_b388, 0x80), (0x10_b65c, 3), (0x10_b65c, 0xbadf_0003)] {
        let result = gsp(|gsp| gsp.after.push((register, value)));
        passed_with(&result, note);
        has(&result.0, "PMU after ACR: core ");
        has(&result.0, &format!("{value:#x}"));
    }
}

/// A read of ours that is refused must not hide what ACR was refused.
#[test]
fn what_acr_left_is_read_first() {
    let changes: [fn(&mut Gsp); 4] = [
        |gsp| gsp.report = Some([0x1b, 0]),
        |gsp| gsp.halt = EVER,
        |gsp| gsp.results = [0, 2],
        |_| {},
    ];
    for change in changes {
        let (board, end) = with(|chip| {
            // The refusal comes with the start, and stands for one of ACR's.
            chip.refuse.push((0x11_1388, [0x100, 0, 0]));
            change(chip.gsp.as_mut().unwrap());
        });
        has(
            &board,
            "flags left by ACR: ring 0x100 0x0, bus 0x0\nthe system part refused 0x111388, code",
        );
        let accesses = accesses(&board);
        let start = accesses.iter().position(|e| *e == START).unwrap();
        let waits = [Read(0x11_165c), Read(0x11_1388)];
        let mut after = accesses[start + 1..]
            .iter()
            .skip_while(|e| waits.contains(e));
        for wanted in FLAGS.iter().chain(&reads_of_refusal()) {
            assert_eq!(after.next(), Some(wanted));
        }
        if end == End::RunOn {
            has(&board, "NOTE: flags were set, and are cleared now");
        }
    }
}

fn reads_of_refusal() -> [Event; 2] {
    [Read(0x12_2120), Read(0x12_212c)]
}

/// In one boot nobody can look at the note of step 3 before step 4.
#[test]
fn it_is_not_started_after_a_step_3_that_was_not_clean() {
    for bit in 0..5 {
        let result = with(|chip| chip.flags_by_reset = [1 << bit, 0, 0]);
        has(&result.0, "NOT A CLEAN PASS");
        let why = "the signed loader: it is not started, because step 3 was not a clean pass";
        no_start(&result, why);
        assert!(!accesses(&result.0).iter().any(|e| matches!(e, Wrote(..))));
    }
    // A refusal that the reset left is none.
    passed(&with(|chip| chip.flags_by_reset = [0x100, 1, 8]));
}

/// All of it together has a limit, too.
#[test]
fn the_step_takes_ten_seconds_at_most() {
    let (board, _) = go(|_| {});
    let begin = {
        let before = board.events().len() - step_4(&board).len();
        let accesses = board.events()[..before]
            .iter()
            .filter(|e| is_access(e))
            .count();
        // The last access of step 3.
        board.chip.borrow().times[accesses - 1]
    };
    // Those in the last look at the image are not judged.
    let judged = board.boundaries.iter().filter(|t| **t > begin).count() as u64 - 4;
    for (all_ms, fits) in [(9_500, true), (10_100, false)] {
        let result = go(|board| {
            board.boundary_slow_from = begin + 1;
            board.boundary_takes = all_ms * 1000 / judged;
        });
        if fits {
            passed(&result);
        } else {
            after_start(&result, "it took longer than 10000 ms");
        }
    }
}

#[test]
fn it_is_not_started_on_a_chip_that_is_not_ready() {
    let away = "the PMU is in reset or does not answer";
    for (offset, bad, why) in [
        (
            0x82_0afc,
            0,
            "fuse GSP has a RISC-V core at 0x820afc reads 0x0",
        ),
        (
            0x82_0afc,
            EVER,
            "fuse GSP has a RISC-V core at 0x820afc does not answer",
        ),
        (0x10_a3c0, 1, away),
        (0x10_a3c0, 0xbadf_1201, away),
        // Without the bit for "in reset".
        (0x10_a3c0, 0xbadf_5040, away),
        (0x10_a3c0, 0xbad0_0000, away),
        (0x10_a0f4, 0xbadf_1201, away),
        (0x10_a0f4, EVER, away),
        (
            0x10_a0f4,
            8,
            "the signed loader: this is a chip for debugging",
        ),
        (
            0x10_b65c,
            3,
            "the signed loader: the PMU's core was started already",
        ),
        (
            0x10_b65c,
            0x4003,
            "the signed loader: the PMU's core was started already",
        ),
        // 128 KiB of it, and 256 bytes less than the image.
        (
            0x1f_a820,
            0x47_f020 << 4,
            "the image for the signed loader is wrong: image, byte 221220: an address outside",
        ),
        (
            0x1f_a820,
            0x47_f041 << 4,
            "the image for the signed loader is wrong: image, byte 266496: it is longer than",
        ),
        // 111 and 256 times 256 bytes, then 256 and 44.
        (
            0x11_0108,
            256 << 9 | 111,
            "the signed loader: the GSP's memories are too small",
        ),
        (
            0x11_0108,
            44 << 9 | 256,
            "the signed loader: the GSP's memories are too small",
        ),
        (
            0x11_0108,
            0xbadf_0000,
            "sizes of the GSP's memories at 0x110108 does not answer",
        ),
        // What was written comes back otherwise.
        (
            0x11_0040,
            0x1234,
            "GSP mailbox 0 at 0x110040 reads 0x1234 after a write",
        ),
        (
            0x11_0044,
            0,
            "GSP mailbox 1 at 0x110044 reads 0x0 after a write",
        ),
        (
            0x11_01c0,
            0x100_2504,
            "place in the GSP's data memory at 0x1101c0 reads 0x1002504",
        ),
        (
            0x11_01c0,
            0xbadf_0000,
            "place in the GSP's data memory at 0x1101c0 does not",
        ),
    ] {
        no_start(&value(offset, bad), why);
    }
    // A pass counts whether the PMU is locked or not.
    let locked = with(|chip| chip.values.extend([(0x10_a0f4, 0x2000), (0x10_b65c, 3)]));
    no_start(
        &locked,
        "the signed loader: the PMU's core was started already",
    );
    passed(&value(0x10_a0f4, 0x2000));
    // An error answer is no pass. And after a failure no program runs there.
    let note = "NOTE: the PMU does not say whether its core was started";
    passed_with(&value(0x10_b65c, 0xbadf_0003), note);
    for boot in [1, 2] {
        let result = value(0x10_b65c, boot);
        passed(&result);
        has_not(&result.0, note);
    }
}

#[test]
fn the_protected_memory_must_be_where_step_2_saw_it() {
    let (board, _) = go(|_| {});
    let before = board.events().len() - step_4(&board).len();
    let read = |e: &Event| matches!(e, Read(_));
    let reads = board.events()[..before].iter().filter(|e| read(e)).count();
    for (at, bad) in [(1, 0x47_e000 << 4), (2, 0x47_f7c0 << 4)] {
        let result = with(|chip| chip.bad_read = Some((reads + at, bad)));
        no_start(&result, "the protected memory is now at 0x47");
    }
}

#[test]
fn a_refused_write_before_the_start_ends_it() {
    const SYS: [u32; 3] = [0x100, 0, 0];
    for offset in [
        0x11_0040, 0x11_1668, 0x11_0180, 0x11_0184, 0x11_01c0, 0x11_01c4,
    ] {
        let result = with(|chip| chip.refuse.push((offset, SYS)));
        no_start(
            &result,
            "the GPU refused a write while the signed loader was handed over",
        );
        has(
            &result.0,
            &format!("the system part refused {offset:#x}, code 0xbadf4100"),
        );
    }
    let bus = with(|chip| chip.refuse.push((0x11_0184, [0, 0, 8])));
    no_start(
        &bus,
        "the GPU refused a write while the signed loader was handed over",
    );
    let fault = with(|chip| chip.refuse.push((0x11_0184, [1, 0, 0])));
    no_start(&fault, "the register ring has a fault");
    // One that a look has left is told, cleared, and no reason to stop.
    let look = with(|chip| chip.flags_at = Some((0x10_a3c0, SYS)));
    passed(&look);
    has(&look.0, "NOTE: flags were set, and are cleared now");
    let look = with(|chip| chip.flags_at = Some((0x11_0878, SYS)));
    passed(&look);
}

#[test]
fn flags_after_a_success() {
    let result = with(|chip| chip.flags_at = Some((0x11_0600, [0x100, 0, 0])));
    passed(&result);
    has(&result.0, "ERROR FLAGS: ring 0x100 0x0, bus 0x0");
    let result = with(|chip| chip.flags_at = Some((0x11_0600, [4, 0, 0])));
    after_start(&result, "the register ring has a fault");
    let result = with(|chip| {
        chip.flags_at = Some((0x11_0600, [0x100, 0, 0]));
        chip.flags_stay = [0x100, 0, 0];
    });
    after_start(&result, "the error flags cannot be cleared");
}

/// The GPU's writes come to light after the flushes, and not before.
#[test]
fn what_acr_writes_to_our_memory_is_found() {
    const PAGE: u64 = 4096;
    let image = 3 * PAGE;
    // Its own copy may change: that is told, of each piece, and the states
    // hide nothing.
    let states =
        "NOTE: the states in our copy of the image have changed: PMU 0x0, GPCCS 0x1, FECS 0x1";
    let result = gsp(|gsp| gsp.writes = vec![image + 20]);
    passed_with(&result, states);
    has_not(&result.0, "our copy has changed");
    has_not(&result.0, "our copy of the image is unchanged");
    let changes = vec![image + 20, image + 0x41000, image + 67 * PAGE + 8];
    let result = gsp(|gsp| gsp.writes = changes);
    passed_with(&result, states);
    has(
        &result.0,
        "NOTE: our copy has changed, first image, byte 266240: ",
    );
    has(
        &result.0,
        "NOTE: our copy has changed, first descriptor, byte 8: ",
    );
    has_not(&result.0, "our copy of the image is unchanged");

    // Nobody was given the rest, and that begins right behind the image, also
    // if a state was changed. The full report comes with it.
    let behind = image + 68 * PAGE;
    let nobodys = "memory that nobody was given has changed, first at";
    for at in [
        image + 0x41100,
        image + 0x41800,
        image + 66 * PAGE + 60,
        image + 67 * PAGE + 2000,
        behind,
        behind + (4 << 20) - 1,
    ] {
        let result = gsp(|gsp| gsp.writes = vec![image + 20, at]);
        failed(&result, nobodys, STRAY, 1);
        has_not(&result.0, "behind the image are unchanged");
        has(&result.0, "guard bands unchanged");
    }
    let guard = gsp(|gsp| gsp.writes = vec![region::SIZE + 5]);
    failed(&guard, "a guard band has changed", STRAY, 1);
    has_not(&guard.0, "step 4 of 4 done");
    has_not(&guard.0, "guard bands unchanged\nGPU step 4");
    let both = gsp(|gsp| gsp.writes = vec![behind, region::SIZE + 5]);
    failed(&both, nobodys, STRAY, 1);
    has(&both.0, "also: a guard band has changed");

    // After a failure, too.
    let result = gsp(|gsp| {
        gsp.writes = vec![behind];
        gsp.halt = EVER;
    });
    failed(&result, "GSP core at 0x111388", STRAY, 1);
    has(&result.0, "also: memory that nobody was given has changed");
}

fn passed_with(result: &(Orin, End), note: &str) {
    passed(result);
    has(&result.0, note);
}

#[test]
fn without_the_last_flush_nothing_is_known() {
    // Whatever ACR said: a pass, or not. And whichever of the three it is.
    let memory = "memory flush at 0x070000 did not get there in time";
    let cache = "flush of the GPU's cache at 0x070010 did not get there in time";
    for report in [[0, 0], [0x66, 0]] {
        for (busy, why) in [
            ([EVER, 2, 2], memory),
            ([2, EVER, 2], cache),
            ([2, 2, EVER], memory),
        ] {
            let result = gsp(|gsp| {
                gsp.report = Some(report);
                gsp.flush_busy_after = busy;
                gsp.writes = vec![region::SIZE + 5];
            });
            has(
                &result.0,
                "guards and image NOT KNOWN: the GPU may still hold what it wrote",
            );
            has_not(&result.0, "step 4 of 4 done");
            if report[0] == 0 {
                failed(&result, why, NOT_WRITTEN, 1);
            } else {
                let acr = "the signed loader reports error 0x66";
                failed(&result, acr, NOT_WRITTEN, 1);
                has(&result.0, &format!("also: {why}"));
            }
        }
    }
    // Either bit means "not yet", and an error answer says nothing.
    for (stuck, why) in [
        (1, cache),
        (2, cache),
        (3, cache),
        (
            0xbadf_1201,
            "flush of the GPU's cache at 0x070010 does not answer",
        ),
    ] {
        failed(&value(0x7_0010, stuck), why, NOT_WRITTEN, 1);
    }
}

/// Told to stop at any moment of the step.
#[test]
fn it_stops_when_told_and_never_starts_afterwards() {
    let (board, _) = go(|_| {});
    let before = {
        let (board, _) = go(|board| board.files.clear());
        // Up to the check of the files, three looks and the report's seven.
        let looks = board.boundaries.len();
        looks - 4 - 7
    };
    let mut kinds = [0; 2];
    for stop in board.boundaries.into_iter().skip(before) {
        let (board, end) = go(|board| board.stop_at = Some((stop, Reason::TooHot)));
        if end == End::RunOn {
            // In the last look at the image: the step had passed.
            has(&board, "GPU step 4 of 4 done");
            continue;
        }
        let count = starts(&board);
        kinds[count as usize] += 1;
        failed(
            &(board, end),
            "told to stop: the chip is too hot",
            UNKNOWN,
            count,
        );
    }
    assert!(kinds[0] >= 10 && kinds[1] >= 1, "{kinds:?}");
}

#[test]
fn a_closed_gate_ends_a_wait_but_not_the_report() {
    let (board, _) = gsp(|gsp| gsp.halt = EVER);
    let looks = board.boundaries.len();
    // In the middle of the wait for the halt.
    let stop = board.boundaries[looks - 40];
    let result = go(|board| {
        board.stop_at = Some((stop, Reason::TooHot));
        board.chip.borrow_mut().gsp.as_mut().unwrap().halt = EVER;
    });
    after_start(&result, "told to stop: the chip is too hot");
    let board = &result.0;
    has(board, "GSP core: 0x0 after ");
    has(board, "our copy of the image is unchanged");
    // The one that ended it, one before each of the report's 7 groups, and 4 in
    // the image.
    let closed = board.boundaries.iter().filter(|time| **time >= stop);
    assert_eq!(closed.count(), 1 + 7 + 4);
}

/// Whatever became of the first, there is no second start in a boot.
#[test]
fn there_is_no_second_start() {
    for report in [[0, 0], [0x0b, 13]] {
        let change = |board: &mut Orin| {
            board.chip.borrow_mut().gsp.as_mut().unwrap().report = Some(report);
        };
        let (board, _) = go_and(change, |board| {
            assert_eq!(starts(board), 1);
            assert_eq!(run(board, 4), UNKNOWN);
        });
        has(
            &board,
            "GPU step 4 of 4 FAILED: the signed loader: it was started in this boot already",
        );
        let count = board.events().iter().filter(|e| **e == START).count();
        assert_eq!(count, 1);
    }
    lend(|mut region| {
        assert!(region.take_start().is_some());
        assert!(region.take_start().is_none());
    });
}

#[test]
fn every_file_is_needed_and_looked_at() {
    for i in 0..10 {
        let name = files()[i + 1].0;
        let result = go(|board| {
            board.files.remove(i);
        });
        no_start(&result, &format!("the firmware file {name} was not read"));
        let result = go(|board| board.files[i].1 = &board.files[i].1[1..]);
        no_start(&result, &format!("the firmware file {name} is "));
        for (board, _) in [result] {
            assert!(!accesses(&board).iter().any(|e| matches!(e, Wrote(..))));
        }
    }
}

/// What step 4 may touch.
#[test]
fn step_4_may_touch_only_its_own_list() {
    let mut offsets: Vec<_> = regs::STEP_4.iter().map(|r| r.offset()).collect();
    offsets.sort();
    let mut wanted = vec![
        0x200, 0x1100, 0xcc8c, 0x7_0000, 0x7_0010, 0x10_0e4c, 0x10_0e50, 0x10_0e54, 0x10_0e58,
        0x10_0e5c, 0x10_0e60, 0x10_a0f4, 0x10_a3c0, 0x10_a7b0, 0x10_a988, 0x10_a990, 0x10_b388,
        0x10_b65c, 0x11_0008, 0x11_0040, 0x11_0044, 0x11_00f4, 0x11_0108, 0x11_0168, 0x11_016c,
        0x11_0180, 0x11_0184, 0x11_01c0, 0x11_01c4, 0x11_03c0, 0x11_0600, 0x11_0878, 0x11_1388,
        0x11_1528, 0x11_152c, 0x11_165c, 0x11_1668, 0x12_004c, 0x12_0058, 0x12_005c, 0x12_2120,
        0x12_212c, 0x12_21fc, 0x12_4120, 0x12_412c, 0x12_41fc, 0x17_e39c, 0x1f_a81c, 0x1f_a820,
        0x82_0afc, 0x82_0b1c,
    ];
    wanted.sort();
    assert_eq!(offsets, wanted);
    let written = regs::STEP_4.iter().filter(|r| r.may_write(0));
    let mut written: Vec<_> = written.map(|r| r.offset()).collect();
    written.sort();
    assert_eq!(
        written,
        [0x1100, 0x7_0000, 0x7_0010, 0x11_03c0, 0x11_1668, 0x12_004c]
    );
}

/// The registers with a form of their own take no value in another way.
#[test]
fn nothing_gets_past_the_list() {
    let then = |board: &mut Orin| {
        let gpu = board.map_window(&Powered::granted()).unwrap();
        let chip = board.chip.clone();
        let going = &mut Going::new(board, 1000);
        let (window, _) = Window::identify(Powered::granted(), gpu, regs::STEP_2, going).unwrap();
        let before = chip.borrow().reads_and_writes;
        let mut window = window.for_step_4();
        for register in [
            regs::GSP_CPU,
            regs::GSP_MAILBOX_0,
            regs::GSP_MAILBOX_1,
            regs::GSP_CODE_PLACE,
            regs::GSP_CODE,
            regs::GSP_DATA_PLACE,
            regs::GSP_DATA,
            // And others only read, or not at all.
            regs::PMU_RESET,
            regs::GSP_BOOT_RESULT,
            regs::ENGINES_ON,
            regs::RING_RESULT,
        ] {
            let no = Err(Failure::NotListed(register));
            assert_eq!(window.write_quietly(register, 1), no);
        }
        for register in [
            regs::GSP_CODE,
            regs::GSP_DATA,
            regs::GSP_RESET,
            regs::IDENTITY,
        ] {
            let no = Err(Failure::NotListed(register));
            assert_eq!(window.read_unjudged(register), no);
        }
        // Nor a register list, however good.
        let netlist = Netlist::parse(files()[0].1).unwrap();
        let no = Err(Failure::BadEntry(48, 0));
        assert_eq!(window.write_entry(&netlist.lists[0], 0), no);
        assert_eq!(chip.borrow().reads_and_writes, before);
    };
    let (_, end) = go_and(|_| {}, then);
    assert_eq!(end, End::RunOn);
}

/// NVIDIA's driver reads the boot configuration only from an open core.
#[test]
fn the_report_does_not_read_from_a_locked_core_what_nvidia_does_not() {
    let reads = |board: &Orin| accesses(board).contains(&Read(0x11_1668));
    let fail = |gsp: &mut Gsp| gsp.report = Some([0x66, 0]);
    let open = gsp(fail).0;
    assert!(reads(&open));
    let locked = gsp(|gsp| {
        fail(gsp);
        gsp.locked = true;
    });
    after_start(&locked, "the signed loader reports error 0x66");
    assert!(!reads(&locked.0));
    has(&locked.0, "0x1100f4 GSP state: 0x00002000, locked");
    has(&locked.0, "GSP boot configuration: not read, locked");
    let silent = gsp(|gsp| {
        fail(gsp);
        gsp.after.push((0x11_00f4, 0xbadf_1201));
    });
    assert!(!reads(&silent.0));
    // Locked all the time, and yet it passes.
    passed(&gsp(|gsp| gsp.locked = true));
}

#[test]
fn the_report_says_what_the_bits_mean() {
    let (board, _) = gsp(|gsp| {
        gsp.report = Some([0x66, 0]);
        gsp.after = vec![
            (0x10_0e5c, 0x8000_0000),
            (0x10_0e54, 0x0000_1203),
            (0x11_0600, 2),
            (0x11_0604, 4),
            (0x11_0608, 0xbadf_1201),
            (0x11_00f4, 0x1008),
        ];
    });
    for line in [
        "0x100e5c memory fault, information: 0x80000000, valid",
        "0x100e54 memory fault, source low: 0x00001203, engine 0x3",
        "0x11016c GSP bus error, state: 0x00000000, there was none",
        "0x110600 GSP memory access: 0x00000002, system memory beside the CPU's caches, virtual",
        "0x110604 GSP memory access: 0x00000004, the GPU's own memory, physical",
        "0x110608 GSP memory access: 0xbadf1201, no answer",
        "0x1100f4 GSP state: 0x00001008, chip for debugging, clearing its memories",
        "0x111388 GSP core: 0x00000010, halted",
        ">> read cache settings, from 0x17e39c",
        ">> read unit enables, from 0x000200",
        ">> read time stamp control, from 0x00cc8c",
    ] {
        has(&board, line);
    }
}
