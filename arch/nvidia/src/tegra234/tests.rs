// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Steps 1 and 2 on the simulated board.

use alloc::{format, vec, vec::Vec};

use smallaios_kernel::work_gate::Reason;

use super::access::{Powered, Window};
use super::region;
use super::regs::{self, Register, Use};
use super::simulator::Event::{Asked, Mapped, Read, Wrote};
use super::simulator::{tree, Event, Orin, Treatment, LIKE, SECOND};
use super::steps::{parse_limit, run, Board, End, Failure, Going, LimitError};
use super::window::{plan, Plan, BLOCK};

const CLK: u32 = 22;
const PG: u32 = 66;
const ENABLE: u32 = 7 << 24;
const SET_RATE: u32 = 2 << 24;
const GET_RATE: u32 = 1 << 24;
const IS_ENABLED: u32 = 6 << 24;
const ROUND_RATE: u32 = 3 << 24;

/// Run up to a step, and check what must hold for every run whatsoever.
fn go(mut board: Orin, limit: u32) -> Orin {
    assert_eq!(run(&mut board, limit), End::RunOn);
    let events = board.events();
    // Each register access has its line just before it, and that line had
    // the serial port for itself. Repeated reads of the one register that is
    // waited for share theirs.
    let mut last_offset = None;
    for (i, event) in events.iter().enumerate() {
        let (Read(offset) | Wrote(offset, _)) = event else {
            continue;
        };
        match &events[..i] {
            [.., Event::Flushed, Event::Announced(line), Event::Flushed] => {
                assert!(line.contains(&format!("{offset:#08x}")), "{line}")
            }
            [.., Read(before)] => assert_eq!((before, Some(*offset)), (offset, last_offset)),
            other => panic!("{event:?} right after {:?}", other.last()),
        }
        last_offset = Some(*offset);
    }
    // At least one temperature check in every 100 ms, and at its own rate.
    let end = board.now();
    let mut times = board.boundaries.clone();
    times.push(end);
    for pair in times.windows(2) {
        assert!(pair[1] - pair[0] <= SECOND / 10 + 100, "{pair:?}");
    }
    board
}

fn has(board: &Orin, text: &str) {
    assert!(
        board.text().contains(text),
        "no '{text}' in:\n{}",
        board.text()
    );
}

/// The run failed in this step with these words, and touched nothing later.
fn failed(board: &Orin, step: u32, why: &str) {
    has(board, &format!("GPU step {step} of 2 FAILED: {why}"));
    let text = board.text();
    let last: Vec<_> = text.lines().rev().take(2).collect();
    assert_eq!(
        last[0],
        "No further GPU access in this boot. The board runs on"
    );
    assert!(last[1].contains("FAILED"));
}

fn accesses(board: &Orin) -> usize {
    board.chip.borrow().reads_and_writes
}

fn questions() -> Vec<Event> {
    let mut wanted = vec![Asked([PG, 2, 35, 0, 0])];
    let ask = |command, clock| (CLK, command | clock);
    let mut clocks = Vec::new();
    for clock in [304, 41, 236, 40, 31] {
        clocks.push(ask(IS_ENABLED, clock));
        clocks.push(ask(GET_RATE, clock));
    }
    // Words a short message does not have keep their old content, so only
    // the first is compared here; the kernel's tests have the layouts.
    wanted.extend(clocks.into_iter().map(|(n, w)| Asked([n, w, 0, 0, 0])));
    wanted.push(Asked([CLK, ROUND_RATE | 41, 0, 306_000_000, 0]));
    wanted
}

/// Leave out words that a message does not have.
fn tidy(events: Vec<Event>) -> Vec<Event> {
    events
        .into_iter()
        .map(|event| match event {
            Asked([CLK, first, ..]) if !matches!(first >> 24, 2 | 3) => {
                Asked([CLK, first, 0, 0, 0])
            }
            Asked([PG, first, second, third, _]) => Asked([PG, first, second, third, 0]),
            other => other,
        })
        .collect()
}

/// Everything the first run does to the power controller and the GPU, in
/// order. A change here changes what happens on the board.
#[test]
fn a_good_run_does_exactly_this() {
    let board = go(Orin::new(), 2);
    let mut wanted = questions();
    wanted.extend([
        Asked([PG, 1, 35, 1, 0]),
        Asked([CLK, ENABLE | 304, 0, 0, 0]),
        Asked([CLK, ENABLE | 40, 0, 0, 0]),
        Mapped,
        Read(0x000000),
        Read(0x820434),
        Read(0x820410),
        Read(0x8205ec),
        Read(0x820684),
        Read(0x821040),
        Read(0x820c1c),
        Asked([CLK, SET_RATE | 41, 0, 306_000_000, 0]),
        Asked([CLK, GET_RATE | 41, 0, 0, 0]),
        Asked([CLK, ENABLE | 41, 0, 0, 0]),
        Asked([CLK, GET_RATE | 41, 0, 0, 0]),
        Wrote(0xb81610, 0xffff_ffff),
        Wrote(0x12004c, 4),
        Read(0x12004c),
        Read(0x12004c),
        Read(0x12004c),
        Read(0x12004c),
        Read(0x120050),
        Read(0x1fa81c),
        Read(0x1fa820),
        Read(0x502608),
    ]);
    assert_eq!(tidy(board.deeds()), wanted);
    for line in [
        "gpu node ok: 0x17000000, 16 MiB",
        "window: unmapped",
        "power: state 1, as last asked for. No proof",
        "clock GPUSYS: enabled=0",
        "clock memory: 204000000 Hz",
        "GPU step 1 of 2 done",
        ">> GPU power-up in 20 s. Cut the power now to stop.",
        ">> GPU power-up in 1 s. Cut the power now to stop.",
        "chip 17b, identity 0xb7b000a1",
        "secure 0x1, isolation 0x1, protected memory 0x1, auto-fetch off 0x0, debug 0x0",
        "clock GPC 0: set to 306000000 Hz before switching it on",
        "clock GPC 0: on, 306000000 Hz",
        "gpcs 1, tpcs 4 in GPC 0 (register 0x4)",
        "wpr1 0x47f000000 to 0x47f7e0000, size 0x7e0000",
        "The GPU stays powered and idle",
    ] {
        has(&board, line);
    }
    assert!(board.text().ends_with("GPU step 2 of 2 done"));
    // The window has its entries, and the monitor looked once a second
    // through the countdown and the reading.
    assert!(matches!(
        plan(&board.entries, 0x1700_0000, LIKE),
        Ok(Plan::Mapped)
    ));
    let temperatures = board.chip.borrow().temperatures.clone();
    assert!((20..=23).contains(&temperatures.len()), "{temperatures:?}");
    for pair in temperatures.windows(2) {
        assert!(pair[1] - pair[0] < SECOND * 11 / 10);
    }
}

#[test]
fn without_a_limit_nothing_happens() {
    let mut board = Orin::new();
    assert_eq!(run(&mut board, 0), End::RunOn);
    assert!(board.events().is_empty() && board.boundaries.is_empty());
}

#[test]
fn step_1_only_asks() {
    let mut board = Orin::new();
    assert_eq!(run(&mut board, 1), End::RunOn);
    assert_eq!(tidy(board.deeds()), questions());
    assert_eq!(board.entries, [0; 8]);
    assert!(board.text().ends_with("GPU step 1 of 1 done"));
    assert!(!board.text().contains("power-up"));
}

#[test]
fn without_its_memory_and_files_step_3_ends_at_once() {
    // A limit beyond the image is the image's own.
    for (limit, last) in [(3, 3), (99, 7)] {
        let board = go(Orin::new(), limit);
        has(&board, &format!("GPU step 2 of {last} done"));
        has(
            &board,
            &format!(
                "GPU step 3 of {last} FAILED: the firmware file NETC_img_prod_encrypted.bin was not"
            ),
        );
        assert_eq!(accesses(&board), 17);
    }
}

#[test]
fn an_unexpected_device_tree_ends_it_at_once() {
    let good = 0x1700_0000;
    let size = 0x100_0000;
    for (tree, why) in [
        (Vec::new(), "there is no device tree"),
        (
            tree(Some("okay"), "nvidia,gv11b", good, size),
            "no nvidia,ga10b in the device tree",
        ),
        (
            tree(Some("disabled"), "nvidia,ga10b", good, size),
            "the device tree has it disabled",
        ),
        (
            tree(Some("okay"), "nvidia,ga10b", 0x1800_0000, size),
            "the device tree has it at 0x18000000, 0x1000000 bytes; this driver knows \
             0x17000000, 0x1000000 bytes",
        ),
        (
            tree(Some("okay"), "nvidia,ga10b", good, size / 2),
            "the device tree has it at 0x17000000, 0x800000 bytes",
        ),
    ] {
        let mut board = Orin::new();
        board.tree = tree;
        let board = go(board, 2);
        failed(&board, 1, why);
        assert!(board.deeds().is_empty());
    }
    // No status means enabled.
    let mut board = Orin::new();
    board.tree = tree(None, "nvidia,ga10b", good, size);
    has(&go(board, 2), "GPU step 2 of 2 done");
}

#[test]
fn a_question_may_be_refused_but_not_ignored() {
    let every = [
        (PG, 2),
        (CLK, IS_ENABLED | 304),
        (CLK, GET_RATE | 236),
        (CLK, IS_ENABLED | 31),
        (CLK, GET_RATE | 31),
        (CLK, ROUND_RATE | 41),
    ];
    for (number, first) in every {
        let board = go(Orin::new().treat(number, first, Treatment::Refuse(-22)), 2);
        has(&board, "refused, error -22");
        has(&board, "GPU step 2 of 2 done");
        for (treatment, name) in [
            (Treatment::Silent, "timeout"),
            (Treatment::Miscount, "channel-broken"),
        ] {
            let board = go(Orin::new().treat(number, first, treatment), 2);
            failed(&board, 1, "no answer to the request to say how the GPU is");
            has(&board, name);
            // It was the last request, and it changed nothing.
            assert!(matches!(board.deeds().last(),
                Some(Asked([n, f, ..])) if (*n, *f) == (number, first)));
            assert_eq!(accesses(&board), 0);
        }
    }
}

/// Number of accesses a run had made when one of its requests failed.
fn accesses_before(first: u32) -> usize {
    let board = go(Orin::new(), 2);
    let deeds = board.deeds();
    let start = deeds
        .iter()
        .position(|e| matches!(e, Asked([PG, 1, ..])))
        .unwrap();
    let at = deeds[start..]
        .iter()
        .position(|e| matches!(e, Asked([_, f, ..]) if *f == first))
        .unwrap();
    deeds[..start + at]
        .iter()
        .filter(|e| matches!(e, Read(_) | Wrote(..)))
        .count()
}

#[test]
fn a_failed_request_is_followed_by_no_access() {
    for (number, first, what) in [
        (PG, 1, "switch the GPU's power on"),
        (CLK, ENABLE | 304, "switch the GPUSYS clock on"),
        (CLK, ENABLE | 41, "switch a GPC clock on"),
    ] {
        let before = accesses_before(first);
        assert_eq!(
            before,
            if first == 1 || first == ENABLE | 304 {
                0
            } else {
                7
            }
        );
        for (treatment, why) in [
            (
                Treatment::Refuse(-13),
                format!("the power controller refused to {what}: error -13"),
            ),
            (
                Treatment::Silent,
                format!("no answer to the request to {what} (timeout)"),
            ),
            (
                Treatment::Miscount,
                format!("no answer to the request to {what} (channel-broken)"),
            ),
        ] {
            let board = go(Orin::new().treat(number, first, treatment), 2);
            failed(&board, 2, &why);
            assert_eq!(accesses(&board), before, "{first:#x} {treatment:?}");
            assert!(matches!(board.deeds().last(),
                Some(Asked([n, f, ..])) if (*n, *f) == (number, first)));
            // The monitor's next question gets its answer all the same.
            let mut board = board;
            let looked = board.chip.borrow().temperatures.len();
            board.chip.borrow_mut().time += 2 * SECOND;
            assert_eq!(board.boundary(), Ok(()));
            assert_eq!(board.chip.borrow().temperatures.len(), looked + 1);
        }
    }
}

#[test]
fn only_the_fuse_clock_may_be_refused() {
    let first = ENABLE | 40;
    let board = go(Orin::new().treat(CLK, first, Treatment::Refuse(-22)), 2);
    has(&board, "FUSE clock refused, error -22. Going on");
    has(&board, "GPU step 2 of 2 done");
    let board = go(Orin::new().treat(CLK, first, Treatment::Silent), 2);
    failed(
        &board,
        2,
        "no answer to the request to switch the FUSE clock on",
    );
    assert_eq!(accesses(&board), 0);
}

/// Everything about the clock of GPC 0 after the questions of step 1.
fn gpc_requests(board: &Orin) -> Vec<Event> {
    tidy(board.deeds())
        .split_off(questions().len())
        .into_iter()
        .filter(|e| matches!(e, Asked([CLK, first, ..]) if first & 0xff_ffff == 41))
        .collect()
}

const SET: Event = Asked([CLK, SET_RATE | 41, 0, 306_000_000, 0]);
const GET: Event = Asked([CLK, GET_RATE | 41, 0, 0, 0]);
const ON: Event = Asked([CLK, ENABLE | 41, 0, 0, 0]);

#[test]
fn a_gpc_clock_never_starts_above_the_limit() {
    let board = go(Orin::new(), 2);
    assert_eq!(gpc_requests(&board), [SET, GET, ON, GET]);
    let started = board.chip.borrow().gpcs_started_at.clone();
    assert_eq!(started, [(41, 306_000_000)]);
    assert!(!board.text().contains("OLD ORDER"));
}

/// The one refusal that does not end the step: a rate for a clock that is off.
#[test]
fn a_rate_refused_while_off_is_asked_for_again_once_it_is_on() {
    let refusing = || Orin::new().treat(CLK, SET_RATE | 41, Treatment::RefuseOff(-22));
    let board = go(refusing(), 2);
    has(
        &board,
        "clock GPC 0: rate refused before switching it on, error -22. OLD ORDER",
    );
    has(&board, "clock GPC 0: on, 306000000 Hz");
    has(&board, "GPU step 2 of 2 done");
    assert_eq!(gpc_requests(&board), [SET, ON, SET, GET]);
    // This is what the new order avoids.
    let started = board.chip.borrow().gpcs_started_at.clone();
    assert_eq!(started, [(41, 918_000_000)]);

    // Refused again: nothing more is tried.
    let board = go(
        Orin::new().treat(CLK, SET_RATE | 41, Treatment::Refuse(-13)),
        2,
    );
    failed(
        &board,
        2,
        "the power controller refused to set a GPC clock's rate: error -13",
    );
    assert_eq!(gpc_requests(&board), [SET, ON, SET]);
    assert_eq!(accesses(&board), 7);

    // Every other failure in the old order ends it, too.
    let too_fast = Treatment::AnswerOn([918_000_000, 0]);
    for (first, treatment, why, requests) in [
        (
            ENABLE,
            Treatment::Refuse(-13),
            "refused to switch a GPC clock on",
            2,
        ),
        (
            GET_RATE,
            Treatment::RefuseOn(-13),
            "refused to read a GPC clock's rate",
            4,
        ),
        (
            GET_RATE,
            too_fast,
            "the GPC 0 clock runs at 918000000 Hz",
            4,
        ),
    ] {
        let board = go(refusing().treat(CLK, first | 41, treatment), 2);
        failed(&board, 2, "");
        has(&board, why);
        assert_eq!(gpc_requests(&board).len(), requests, "{why}");
        assert_eq!(accesses(&board), 7);
    }
}

#[test]
fn no_answer_about_the_rate_ends_it_with_the_clock_off() {
    for (treatment, name) in [
        (Treatment::Silent, "timeout"),
        (Treatment::Miscount, "channel-broken"),
    ] {
        let board = go(Orin::new().treat(CLK, SET_RATE | 41, treatment), 2);
        failed(
            &board,
            2,
            "no answer to the request to set a GPC clock's rate before switching it on",
        );
        has(&board, name);
        assert_eq!(gpc_requests(&board), [SET]);
        assert_eq!(accesses(&board), 7);
    }
}

#[test]
fn a_gpc_clock_that_is_too_fast_or_stands_still_ends_it_before_the_ring() {
    let first = GET_RATE | 41;
    for (words, good) in [
        ([408_000_000, 0], true),
        ([1, 0], true),
        ([0, 0], false),
        ([408_000_001, 0], false),
        ([306_000_000, 1], false),
        ([u32::MAX, u32::MAX], false),
    ] {
        // Read back wrong while it is off: it is never switched on.
        let off = go(Orin::new().treat(CLK, first, Treatment::Answer(words)), 2);
        // And only once it is on.
        let on = go(Orin::new().treat(CLK, first, Treatment::AnswerOn(words)), 2);
        if good {
            has(&off, "GPU step 2 of 2 done");
            has(&on, "GPU step 2 of 2 done");
            continue;
        }
        for (board, requests) in [(off, &[SET, GET][..]), (on, &[SET, GET, ON, GET])] {
            failed(&board, 2, "the GPC 0 clock runs at");
            assert_eq!(gpc_requests(&board), requests);
            assert_eq!(accesses(&board), 7);
        }
    }
    for (treatment, requests) in [
        (Treatment::Refuse(-13), &[SET, GET][..]),
        (Treatment::RefuseOn(-13), &[SET, GET, ON, GET]),
    ] {
        let board = go(Orin::new().treat(CLK, first, treatment), 2);
        failed(
            &board,
            2,
            "the power controller refused to read a GPC clock's rate",
        );
        assert_eq!(gpc_requests(&board), requests);
    }
}

#[test]
fn a_second_gpc_gets_its_clock() {
    let board = go(Orin::new().value(0x820c1c, 0), 2);
    has(&board, "gpcs 2, tpcs 4");
    let deeds = tidy(board.deeds());
    let at = |event: Event| deeds.iter().position(|e| *e == event).unwrap();
    let set = at(Asked([CLK, SET_RATE | 236, 0, 306_000_000, 0]));
    assert_eq!(
        deeds[set + 1..set + 4],
        [GET_RATE, ENABLE, GET_RATE].map(|c| Asked([CLK, c | 236, 0, 0, 0]))
    );
    assert!(set < at(Wrote(0x12004c, 4)));
    let started = board.chip.borrow().gpcs_started_at.clone();
    assert_eq!(started, [(41, 306_000_000), (236, 306_000_000)]);
    for treatment in [Treatment::Refuse(-1), Treatment::Silent] {
        let board = Orin::new().value(0x820c1c, 0);
        let board = go(board.treat(CLK, ENABLE | 236, treatment), 2);
        failed(&board, 2, "");
        assert_eq!(accesses(&board), 7);
    }
}

#[test]
fn another_chip_is_not_touched_further() {
    for value in [0, 0xb7a0_00a1, 0x17b, 0xa7b0_00a1, 0x1400_00a1] {
        let board = go(Orin::new().value(0, value), 2);
        failed(
            &board,
            2,
            &format!("unexpected chip, identity {value:#010x}"),
        );
        assert_eq!(accesses(&board), 1);
    }
}

/// All registers a good run reads, with the number of accesses up to each.
const READ_BY_STEP_2: [(u32, usize); 12] = [
    (0x000000, 1),
    (0x820434, 2),
    (0x820410, 3),
    (0x8205ec, 4),
    (0x820684, 5),
    (0x821040, 6),
    (0x820c1c, 7),
    (0x12004c, 10),
    (0x120050, 14),
    (0x1fa81c, 15),
    (0x1fa820, 16),
    (0x502608, 17),
];

#[test]
fn a_register_that_does_not_answer_ends_it() {
    for (offset, count) in &READ_BY_STEP_2[..11] {
        for value in [u32::MAX, 0xbadf_0000, 0xbadf_1201, 0xbadf_ffff, 0xbad0_0100] {
            let board = go(Orin::new().value(*offset, value), 2);
            failed(&board, 2, "");
            has(
                &board,
                &format!("at {offset:#08x} does not answer, it reads {value:#010x}"),
            );
            assert_eq!(accesses(&board), *count, "{offset:#x}");
        }
    }
}

/// Nobody has seen this one read before the graphics engine was reset.
#[test]
fn units_that_do_not_answer_are_only_reported() {
    for value in [u32::MAX, 0xbadf_1201] {
        let board = go(Orin::new().value(0x502608, value), 2);
        has(&board, "wpr1 0x47f000000 to 0x47f7e0000, size 0x7e0000");
        has(&board, "wpr1 is apart from all memory in use");
        has(
            &board,
            &format!("gpcs 1, tpcs unknown: no answer, the register reads {value:#010x}"),
        );
        assert!(board.text().ends_with("GPU step 2 of 2 done"));
        assert_eq!(accesses(&board), 17);
    }
}

#[test]
fn each_wrong_fuse_ends_it() {
    for (offset, value, wanted, count) in [
        (0x820434, 0, "not 0", 2),
        (0x820410, 0, "not 0", 3),
        (0x8205ec, 0, "bit 0 set", 4),
        (0x8205ec, 2, "bit 0 set", 4),
        (0x820684, 1, "bit 0 clear", 5),
        (0x820684, 3, "bit 0 clear", 5),
        // No first GPC.
        (0x820c1c, 1, "bit 0 clear", 7),
        (0x820c1c, 3, "bit 0 clear", 7),
    ] {
        let board = go(Orin::new().value(offset, value), 2);
        failed(&board, 2, "fuse ");
        has(
            &board,
            &format!("at {offset:#08x} reads {value:#x}, wanted {wanted}"),
        );
        assert_eq!(accesses(&board), count);
    }
    // Only reported.
    has(&go(Orin::new().value(0x821040, 1), 2), "debug 0x1");
}

#[test]
fn a_ring_that_does_not_start_ends_it() {
    let board = Orin::new().ring_busy(u32::MAX).value(0x120058, 9);
    let board = go(board, 2);
    failed(
        &board,
        2,
        "the register ring did not finish: command at 0x12004c reads 0x4, wanted 0; \
         error status 0x9",
    );
    // 7 before, 2 writes, 60 looks, the error status.
    assert_eq!(accesses(&board), 70);
    let waited: Vec<_> = board.deeds();
    assert_eq!(waited.iter().filter(|e| **e == Read(0x12004c)).count(), 60);
    // The last of the 60 looks still counts.
    has(&go(Orin::new().ring_busy(59), 2), "GPU step 2 of 2 done");
    let board = go(Orin::new().ring_busy(60), 2);
    failed(&board, 2, "the register ring did not finish");

    let board = go(Orin::new().value(0x120050, 2).value(0x120058, 1), 2);
    failed(
        &board,
        2,
        "the register ring did not connect: result 0x2, wanted bit 0 set; error status 0x1",
    );
    let unreadable = Orin::new().value(0x120050, 0).value(0x120058, u32::MAX);
    failed(&go(unreadable, 2), 2, "the register ring did not connect");
}

#[test]
fn protected_memory_must_exist() {
    for (start, end) in [
        (0, 0),
        (0, 0x47f_7e00),
        (0x47f_0000, 0),
        (0x47f_0000, 0x47f_0000),
        (0x47f_7e00, 0x47f_0000),
        // Only bits that do not belong to the address.
        (0xf, 0xf),
    ] {
        let board = go(Orin::new().value(0x1fa81c, start).value(0x1fa820, end), 2);
        failed(&board, 2, "no protected memory");
        has(&board, "the signed loader cannot work");
    }
}

#[test]
fn protected_memory_must_be_apart_from_ours() {
    // It is at 0x47f000000 to 0x47f7e0000.
    for (start, end, good) in [
        (0x4_7f00_0000, 0x4_7f00_1000, false),
        (0x4_7000_0000, 0x4_7f00_0001, false),
        (0x4_7000_0000, 0x4_7f00_0000, true),
        (0x4_7f7d_f000, 0x4_7f7e_0000, false),
        (0, u64::MAX, false),
        // Its last block may be the one that begins at its end.
        (0x4_7f7e_0000, 0x4_8000_0000, false),
        (0x4_7f7f_ffff, 0x4_8000_0000, false),
        (0x4_7f80_0000, 0x4_8000_0000, true),
    ] {
        let mut board = Orin::new();
        board.memory.push(super::Memory {
            name: "the model",
            start,
            end,
        });
        let board = go(board, 2);
        if good {
            has(&board, "GPU step 2 of 2 done");
        } else {
            failed(&board, 2, "the protected memory 0x47f000000 to 0x47f7e0000");
            has(&board, "in use, the model");
        }
    }
    let mut board = Orin::new();
    board.memory.clear();
    failed(
        &go(board, 2),
        2,
        "nobody knows which memory the kernel uses",
    );
}

#[test]
fn a_window_that_cannot_be_mapped_ends_it_before_power() {
    let mut board = Orin::new();
    board.entries[3] = LIKE;
    let entries = board.entries;
    let board = go(board, 2);
    failed(&board, 1, "register window: part of the window is mapped");
    assert_eq!(board.entries, entries);
    assert!(board.deeds().is_empty());
}

#[test]
fn work_that_is_told_to_stop_stops() {
    // In step 1, in the countdown, in the middle of step 2.
    let whole = {
        let mut board = go(Orin::new(), 2);
        board.now()
    };
    for (stop, before_power) in [
        (5 * SECOND, true),
        (15 * SECOND, true),
        (whole - 600, false),
    ] {
        let mut board = Orin::new();
        board.stop_at = Some((stop, Reason::TooHot));
        let board = go(board, 2);
        has(&board, "FAILED: told to stop: the chip is too hot");
        let powered = board
            .deeds()
            .iter()
            .any(|e| matches!(e, Asked([PG, 1, ..])));
        assert_eq!(powered, !before_power);
        // At once, not only at the end of the countdown.
        assert!(board.boundaries.last().unwrap() - stop < SECOND / 10);
        assert!(accesses(&board) < 17);
    }
}

/// Too warm for new work, but not so that running work must end.
#[test]
fn a_gate_that_closes_in_the_countdown_keeps_the_power_off() {
    // The countdown ends 20 s after step 1, which takes next to nothing.
    let power_at = {
        let mut board = Orin::new();
        assert_eq!(run(&mut board, 1), End::RunOn);
        board.now() + 20 * SECOND
    };
    for (from, reason) in [
        (6 * SECOND, Reason::TooHot),
        (6 * SECOND, Reason::TemperatureUnknown),
        (power_at, Reason::TooHot),
    ] {
        let mut board = Orin::new();
        board.refuse_at = Some((from, reason));
        let board = go(board, 2);
        failed(&board, 2, &format!("no new work is accepted: {reason}"));
        has(&board, "GPU power-up in 1 s");
        assert_eq!(tidy(board.deeds()), questions());
        assert!(!board.text().contains("ask the power controller"));
    }
    // Once it has begun, it may finish.
    let mut board = Orin::new();
    board.refuse_at = Some((power_at + SECOND / 100, Reason::TooHot));
    has(&go(board, 2), "GPU step 2 of 2 done");
}

#[test]
fn a_step_that_takes_too_long_ends() {
    // Step 1 has 13 boundaries, step 2 has 22.
    let mut board = Orin::new();
    board.boundary_takes = SECOND * 145 / 1000;
    let before = board.now();
    assert_eq!(run(&mut board, 2), End::RunOn);
    failed(&board, 2, "it took longer than 3000 ms");
    assert!(accesses(&board) > 0);
    let took = board.now() - before;
    assert!(took < 25 * SECOND + SECOND / 4, "{took}");

    let mut board = Orin::new();
    board.boundary_takes = SECOND / 5;
    assert_eq!(run(&mut board, 2), End::RunOn);
    failed(&board, 1, "it took longer than 2000 ms");
}

/// The list of a step holds, whatever the code of the step asks for.
#[test]
fn a_register_that_is_not_listed_is_not_accessed() {
    static LIST: [Register; 2] = [regs::IDENTITY, regs::RING_RESULT];
    // Wake the chip up, so that the simulator would let the access through.
    let mut board = go(Orin::new(), 2);
    let before = accesses(&board);
    let gpu = board.map_window(&Powered::granted()).unwrap();
    let mut going = Going::new(&mut board, 1000);
    let (mut window, _) = Window::identify(Powered::granted(), gpu, &LIST, &mut going).unwrap();
    let later = Register::invented("GSP reset", 0x1103c0, Use::Both);
    for register in [later, regs::RING_COMMAND, regs::INTERRUPTS_OFF] {
        let refused = Err(Failure::NotListed(register));
        assert_eq!(window.write(register, 1, &mut going), refused);
        assert!(window.read(register, &mut going).is_err());
        assert!(window.wait_for_zero(register, 1, 1, &mut going).is_err());
    }
    // Listed, but only for reading. And one written only.
    assert!(window.write(regs::RING_RESULT, 1, &mut going).is_err());
    assert_eq!(window.read(regs::RING_RESULT, &mut going), Ok(1));
    assert_eq!(accesses(&board), before + 2);

    let offsets: Vec<_> = regs::STEP_2.iter().map(|r| r.offset()).collect();
    let mut wanted: Vec<_> = READ_BY_STEP_2.iter().map(|(o, _)| *o).collect();
    wanted.extend([0x120058, 0xb81610]);
    wanted.sort();
    let mut sorted = offsets;
    sorted.sort();
    assert_eq!(sorted, wanted);
    let written: Vec<_> = regs::STEP_2
        .iter()
        .filter(|r| r.may_write(0))
        .map(|r| r.offset())
        .collect();
    assert_eq!(written, [0xb81610, 0x12004c]);
    assert!(regs::STEP_2
        .iter()
        .all(|r| u64::from(r.offset()) < regs::WINDOW_SIZE));
}

#[test]
fn the_window_is_filled_only_where_nothing_is() {
    const BASE: u64 = 0x1700_0000;
    let mapped: [u64; 8] = core::array::from_fn(|i| 0x0060_0000_1700_0401 + i as u64 * BLOCK);
    // Empty. The entry that serves as the example may be a block or a page.
    for like in [LIKE, 0x0060_0000_032A_0403, 0x0060_0000_0000_0401] {
        assert_eq!(plan(&[0; 8], BASE, like), Ok(Plan::Fill(mapped)));
    }
    // An invalid entry may hold anything.
    assert_eq!(plan(&[0xF0; 8], BASE, LIKE), Ok(Plan::Fill(mapped)));
    // Never executable, even if the example is.
    assert_eq!(plan(&[0; 8], BASE, 0x0320_0401), Ok(Plan::Fill(mapped)));

    assert_eq!(plan(&mapped, BASE, LIKE), Ok(Plan::Mapped));
    let mixed = Err("part of the window is mapped");
    for i in 0..8 {
        let mut entries = mapped;
        entries[i] = 0;
        assert_eq!(plan(&entries, BASE, LIKE), mixed, "one empty");
        let mut entries = [0; 8];
        entries[i] = mapped[i];
        assert_eq!(plan(&entries, BASE, LIKE), mixed, "one mapped");
        // A table below, wherever it lies, among mapped and empty ones.
        for address in [0x4_7000_0000, mapped[i] & 0xffff_f000] {
            let mut entries = mapped;
            entries[i] = address | 3;
            let table = Err("part of the window has a finer table");
            assert_eq!(plan(&entries, BASE, LIKE), table);
            let mut entries = [0; 8];
            entries[i] = address | 3;
            assert_eq!(plan(&entries, BASE, LIKE), mixed);
        }
        let mut entries = mapped;
        entries[i] += BLOCK;
        assert!(plan(&entries, BASE, LIKE).is_err(), "another address");
    }
    assert!(plan(&[0; 8], BASE + 4096, LIKE).is_err());
    assert!(plan(&[0; 8], 1 << 48, LIKE).is_err());
    for like in [0, LIKE & !1, LIKE | 1 << 11, LIKE | 1 << 52] {
        assert!(plan(&[0; 8], BASE, like).is_err());
    }
}

#[test]
fn the_limit_is_a_plain_number_this_image_knows() {
    for (content, wanted) in [
        (&b"0"[..], Ok(0)),
        (b"1", Ok(1)),
        (b"2", Ok(2)),
        (b"2\n", Ok(2)),
        (b"2\r\n", Ok(2)),
        (b" 02\t\r\n\n", Ok(2)),
        (b"", Err(LimitError::Empty)),
        (b" \r\n", Err(LimitError::Empty)),
        (b"2x", Err(LimitError::NotANumber)),
        (b"-1", Err(LimitError::NotANumber)),
        (b"+1", Err(LimitError::NotANumber)),
        (b"1 2", Err(LimitError::NotANumber)),
        (b"1\n2", Err(LimitError::NotANumber)),
        (b"0x2", Err(LimitError::NotANumber)),
        (b"2.0", Err(LimitError::NotANumber)),
        (b"\xef\xbb\xbf2", Err(LimitError::NotANumber)),
        (b"\xff\xfe2\0", Err(LimitError::NotANumber)),
        (b"3", Ok(3)),
        (b"4", Ok(4)),
        (b"5", Ok(5)),
        (b"6", Ok(6)),
        (b"7", Ok(7)),
        (b"8", Ok(8)),
        (b"9", Ok(9)),
        (b"10", Ok(10)),
        (b"11", Err(LimitError::TooHigh(11))),
        (b"99", Err(LimitError::TooHigh(99))),
        (b"4294967298", Err(LimitError::TooHigh(u32::MAX))),
        (b"0000000000000002", Ok(2)),
        (b"00000000000000002", Err(LimitError::TooLong)),
        (b"2                ", Err(LimitError::TooLong)),
    ] {
        assert_eq!(parse_limit(content), wanted, "{content:?}");
    }
}

#[test]
fn a_write_beside_the_gpus_memory_ends_everything() {
    let changed = |board: &Orin| {
        format!("a guard band has changed, first at {:#x}", {
            board.stray_write.unwrap()
        })
    };
    // Nothing strays: said after each step.
    let (region, _memory) = region::tests::here(0);
    let mut board = Orin::new();
    board.region = Some(region);
    let board = go(board, 2);
    assert_eq!(board.text().matches("guard bands unchanged").count(), 2);
    has(&board, "GPU step 2 of 2 done");

    // The step itself went well.
    let mut board = board;
    let after = board.region.as_ref().unwrap().base() + region::SIZE;
    let mut next = Orin::new();
    next.region = board.region.take();
    next.stray_write = Some(after + 5);
    assert_eq!(
        run(&mut next, 2),
        End::SwitchOff("a write outside the GPU's memory")
    );
    has(&next, "GPU step 1 of 2 done");
    let last = format!("GPU step 2 of 2 FAILED: {}: something", changed(&next));
    assert!(next.text().lines().last().unwrap().starts_with(&last));
    assert!(!next.text().contains("The board runs on"));

    // The step failed, too: both are said.
    let mut both = Orin::new().value(0, 0);
    both.region = next.region.take();
    // Undo the first write, and change the other guard.
    // SAFETY: in `_memory`, which outlives the region.
    unsafe { *((after + 5) as *mut u8) ^= 1 };
    both.stray_write = Some(both.region.as_ref().unwrap().span().0);
    assert_eq!(
        run(&mut both, 2),
        End::SwitchOff("a write outside the GPU's memory")
    );
    has(&both, "GPU step 2 of 2 FAILED: unexpected chip");
    has(&both, &changed(&both));
}

/// The reading stage of `orin-llm-speed-v1`: two more reads in step 2, right
/// after the other fuses, and nothing else changes.
#[cfg(feature = "orin-rates")]
#[test]
fn the_reading_stage_also_reads_the_units_in_force_and_changes_nothing_else() {
    let plain = go(Orin::new(), 2);
    assert!(!plain.text().contains("units in force"));
    let mut board = Orin::new().value(0x820c38, 0xc).value(0x820d38, 0x2);
    board.reads_units = true;
    let board = go(board, 2);
    has(
        &board,
        "units in force, TPCs of GPC 0 off: mask 0xc, so 2 off",
    );
    has(&board, "units in force, FBPs off: mask 0x2, so 1 off");
    // And the board is told both, for the stage that asked for two units.
    assert_eq!(board.units_told, Some((Some(0xc), Some(0x2))));
    assert_eq!(plain.units_told, None);
    let mut wanted = tidy(plain.deeds());
    let at = wanted
        .iter()
        .position(|event| *event == Read(0x820c1c))
        .unwrap();
    wanted.splice(at + 1..at + 1, [Read(0x820c38), Read(0x820d38)]);
    assert_eq!(tidy(board.deeds()), wanted);
    // Nothing was written that a run without the stage does not write.
    assert!(regs::STEP_2_AND_UNITS[..regs::STEP_2.len()] == *regs::STEP_2);
    assert_eq!(regs::STEP_2_AND_UNITS.len(), regs::STEP_2.len() + 2);
}

/// This crate's tests link the kernel as a kernel for the board is built:
/// not as its own tests are, and without QEMU's stand-in. Such a kernel knows
/// the one memory floor, and its image offers one stage that changes a rate:
/// T2, which sends that floor.
#[cfg(feature = "orin-rates")]
#[test]
fn a_kernel_for_the_board_knows_one_floor_and_offers_only_t2_with_it() {
    use smallaios_kernel::tegra234::raise::Floor;
    use smallaios_kernel::tegra234::stage::{Image, Stage};
    assert!(Floor::chosen().is_some());
    for (stage, rates) in Image::BOARD.stages {
        assert_eq!(stage.changes_a_rate(), *stage == Stage::T2);
        assert!(rates.is_empty());
    }
}
