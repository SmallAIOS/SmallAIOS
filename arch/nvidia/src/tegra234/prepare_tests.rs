// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step 3 on the simulated board. The netlist file is invented by the test.

extern crate std;

use alloc::{format, string::String, vec, vec::Vec};
use std::sync::{Mutex, OnceLock};

use smallaios_kernel::work_gate::Reason;

use super::netlist::tests::{entries, entry, good, write};
use super::region::{self, tests::Low};
use super::regs;
use super::simulator::Event::{
    self, Announced, Asked, Cleaned, Flushed, Mapped, Read, Said, Wrote,
};
use super::simulator::{Chip, Orin, Treatment, SECOND};
use super::steps::{run, End};

const STRAY: End = End::SwitchOff("a write outside the GPU's memory");
const UNKNOWN: End = End::SwitchOff("a GPU step failed after it had changed the GPU");

fn file() -> &'static [u8] {
    static FILE: OnceLock<Vec<u8>> = OnceLock::new();
    FILE.get_or_init(good)
}

/// A run with a limit of 3, on memory of its own for as long as it lasts.
fn go(change: impl FnOnce(&mut Orin)) -> (Orin, End) {
    static FREE: Mutex<Vec<Low>> = Mutex::new(Vec::new());
    let free = FREE.lock().unwrap().pop();
    let low = free.unwrap_or_else(Low::new);
    // SAFETY: whoever had this memory before dropped its region below.
    let mut board = Orin::ready(unsafe { low.region() }, file());
    change(&mut board);
    let end = run(&mut board, 3);
    board.region = None;
    FREE.lock().unwrap().push(low);
    (board, end)
}

fn with(change: impl FnOnce(&mut Chip)) -> (Orin, End) {
    go(|board| change(&mut board.chip.borrow_mut()))
}

fn has(board: &Orin, text: &str) {
    assert!(
        board.text().contains(text),
        "no '{text}' in:\n{}",
        board.text()
    );
}

/// Everything from the first line of step 3 on.
fn step_3(board: &Orin) -> Vec<Event> {
    let events = board.events();
    let start = events
        .iter()
        .position(|e| matches!(e, Said(line) if line.starts_with("GPU step 3: prepare")))
        .expect("step 3 did not start");
    events[start..].to_vec()
}

fn is_access(event: &Event) -> bool {
    matches!(event, Read(_) | Wrote(..))
}

fn accesses(board: &Orin) -> Vec<Event> {
    step_3(board).into_iter().filter(is_access).collect()
}

fn writes(board: &Orin) -> usize {
    let events = accesses(board);
    events.iter().filter(|e| matches!(e, Wrote(..))).count()
}

fn passed(result: &(Orin, End)) {
    assert_eq!(result.1, End::RunOn, "{}", result.0.text());
    assert!(result.0.text().ends_with("GPU step 3 of 3 done"));
}

/// Step 3 failed with these words, touched nothing afterwards, and the board
/// ends as it must: it runs on exactly if step 3 has written nothing.
fn failed((board, end): &(Orin, End), why: &str) {
    has(board, &format!("GPU step 3 of 3 FAILED: {why}"));
    let events = step_3(board);
    let at = events
        .iter()
        .position(|e| matches!(e, Said(line) if line.contains("FAILED")))
        .unwrap();
    assert!(!events[at..].iter().any(is_access), "access after the end");
    let text = board.text();
    let last = text.lines().last().unwrap();
    if writes(board) == 0 {
        assert_eq!(*end, End::RunOn, "{text}");
        assert_eq!(
            last,
            "No further GPU access in this boot. The board runs on"
        );
    } else {
        assert_eq!(*end, UNKNOWN, "{text}");
        assert!(last.contains("The board switches itself off. This is intended"));
        assert_eq!(events.last(), Some(&Flushed));
    }
}

const FLAGS: [Event; 3] = [Read(0x120058), Read(0x12005c), Read(0x1100)];

/// All that step 3 does to the GPU, in order. A change here changes what
/// happens on the board.
#[test]
fn a_good_run_does_exactly_this() {
    let result = go(|_| {});
    passed(&result);
    let board = result.0;
    let events = step_3(&board);
    // The first three pages of the region. Cleaned before the first access.
    let pages: Vec<_> = events
        .iter()
        .take_while(|e| !is_access(e))
        .filter_map(|e| match e {
            Cleaned(start, 4096) => Some(*start),
            _ => None,
        })
        .collect();
    let base = pages[0];
    assert!(base.is_multiple_of(2 << 20) && base < 0x2_8000_0000);
    assert_eq!(pages, [base, base + 4096, base + 8192]);

    let mut wanted = vec![Read(0x0224fc)];
    wanted.extend((0..13).map(|i| Read(0x022800 + 4 * i)));
    wanted.extend(FLAGS);
    for offset in [
        0x600, 0x200, 0x100c10, 0x100cc8, 0x100ccc, 0x12006c, 0x100ec0, 0x100800, 0x20200, 0x20204,
        0x20208, 0x2020c, 0x20210, 0x20214,
    ] {
        wanted.push(Read(offset));
    }
    let page = (base >> 8) as u32;
    wanted.extend([
        Wrote(0x1140, 0x9c0001fc),
        Read(0x1140),
        Wrote(0x100c10, page),
        Read(0x100c10),
        Wrote(0x100cc8, page + 0x13),
        Read(0x100cc8),
        Wrote(0x100ccc, page + 0x23),
        Read(0x100ccc),
        // The reset.
        Read(0x600),
        Wrote(0x600, 0x5000_0002),
        Read(0x600),
        Read(0x600),
        Wrote(0x41a610, 0),
        Read(0x41a610),
        Wrote(0x41a610, 1),
        Read(0x41a610),
        Read(0x502610),
        Read(0x502610),
        Read(0x600),
        Wrote(0x600, 0x5000_1002),
        Read(0x600),
        Read(0x600),
        Read(0x600),
        // Until each answers.
        Read(0x40910c),
        Read(0x40910c),
        Read(0x40910c),
        Read(0x41a10c),
        Read(0x41a10c),
    ]);
    let look = || [Read(0x1221fc), Read(0x1241fc)].into_iter().chain(FLAGS);
    wanted.extend(look());
    wanted.extend([Read(0x400500), Wrote(0x400500, 0x1_0101), Read(0x400500)]);
    let mut count = 0;
    for list in &regs::LISTS {
        let list = entries(list);
        count += list.len();
        wanted.extend(
            list.into_iter()
                .map(|(address, value)| Wrote(address, value)),
        );
        wanted.extend(look());
    }
    assert_eq!(count, 582);
    wanted.extend([Read(0x40910c), Read(0x40910c), Read(0x40910c)]);
    wanted.extend([
        Read(0x41a10c),
        Read(0x41a10c),
        Read(0x41a10c),
        Read(0x41a10c),
    ]);
    wanted.extend([Read(0x400700), Read(0x400700), Read(0x400700)]);
    wanted.extend(look());
    assert_eq!(accesses(&board), wanted);

    for line in [
        "GPU step 3: prepare. Starts no program on the GPU",
        "netlist ok: 49 regions, lists 133 + 370 + 75 + 4 = 582 writes",
        "device table: 13 rows, graphics engine 0 has reset number 12",
        "before: ring 0x0 0x0, bus 0x0, engines 0x50001002, units 0x50000020",
        "before: pages 0x0 0x0 0x0, cache slices 0x4 0x4 0x2000004\n",
        "engine clocks: 0xa2601 0xa2610 0xa2610 0xa2610 0xa2610 0xa2610",
        "read back right",
        "engines 0x50001002, 0x50000002, 0x50001002\n",
        "after the reset: no error flag",
        ">> list 48, from 0 of 133",
        ">> list 49, from 368 of 370",
        "list 48: 133 written, refused: no",
        "list 51: 4 written, refused: no",
        "in all 582 writes from the lists, refused: no\nguard bands unchanged\nGPU step 3 of 3 done",
    ] {
        has(&board, line);
    }
    // Interrupts were masked before, and nothing of another step is touched.
    let all = board.events();
    let start = all.len() - events.len();
    assert!(all[..start].contains(&Wrote(0xb81610, u32::MAX)));
    assert_eq!(all.iter().filter(|e| **e == Mapped).count(), 1);
    assert!(!events.iter().any(|e| matches!(e, Asked(_))));
}

/// What is said, and when.
#[test]
fn the_last_line_names_what_comes_next() {
    let (board, _) = go(|_| {});
    let events = step_3(&board);
    let mut line = String::new();
    let mut quiet = false;
    let mut since = 0;
    for (i, event) in events.iter().enumerate() {
        match event {
            Announced(text) => {
                // It had the serial port for itself.
                assert_eq!((&events[i - 1], &events[i + 1]), (&Flushed, &Flushed));
                line = text.clone();
                since = 0;
            }
            // Nothing at all is printed while the engine is in reset.
            Said(_) | Flushed => assert!(!quiet, "printed during the reset"),
            Read(offset) | Wrote(offset, _) => {
                if *event == Wrote(0x600, 0x5000_0002) {
                    quiet = true;
                }
                if *event == Wrote(0x600, 0x5000_1002) {
                    quiet = false;
                }
                let wanted = match offset {
                    0x1140 => "write 0x001140: record bus errors. FIRST CHANGE",
                    0x100c10..0x100cd0 if board_writes(event) => "give the memory unit",
                    0x600 | 0x41a610 | 0x502610 if !line.contains("error flags") => {
                        "reset the graphics"
                    }
                    0x40910c if line.contains("answers") => "read 0x40910c until FECS answers",
                    0x40910c => "wait until FECS has cleared",
                    0x41a10c if line.contains("answers") => "read 0x41a10c until GPCCS answers",
                    0x41a10c => "wait until GPCCS has cleared",
                    0x400500 => "write 0x400500",
                    0x400700 => "wait until the graphics engine is idle",
                    0x1221fc | 0x1241fc => "read the fences 0x1221fc and 0x1241fc",
                    0x20200..0x20218 => "read the engine clocks, from 0x020200",
                    0x224fc..0x22c00 => "read the device table",
                    0x400000..0x500000 => "list ",
                    _ => "",
                };
                assert!(line.contains(wanted), "{event:?} after '{line}'");
                since += 1;
                if line.starts_with("list ") {
                    assert!(since <= 16);
                }
            }
            _ => {}
        }
    }
    let lines = |f: fn(&Event) -> Option<&String>| events.iter().filter_map(f).count();
    let next = lines(|e| match e {
        Announced(line) => Some(line),
        _ => None,
    });
    let lists = lines(|e| match e {
        Announced(line) if line.starts_with("list ") => Some(line),
        _ => None,
    });
    assert_eq!(lists, 9 + 24 + 5 + 1);
    // At 115200 baud and 20 ms of waiting for each `>>` line: below 2 s.
    let characters = board.text().len() - board.text().find("GPU step 3").unwrap();
    let ms = next * 20 + characters / 11;
    assert!(next <= 60 && ms < 2000, "{next} lines, {ms} ms");
}

fn board_writes(event: &Event) -> bool {
    matches!(event, Wrote(..))
}

/// Every read of the step once does not answer.
#[test]
fn a_register_that_does_not_answer_ends_it() {
    let (board, _) = go(|_| {});
    let reads: Vec<u32> = board
        .events()
        .iter()
        .filter_map(|e| match e {
            Read(offset) => Some(*offset),
            _ => None,
        })
        .collect();
    let of_step_3 = accesses(&board)
        .iter()
        .filter(|e| matches!(e, Read(_)))
        .count();
    let start = reads.len() - of_step_3;
    let access = reads.iter().position(|o| *o == 0x400500).unwrap();
    let mut ended = 0;
    for (i, offset) in reads.iter().enumerate().skip(start) {
        // One after the other, so that each kind of answer has its turn.
        let value = [u32::MAX, 0xbadf_1201, 0xbad0_0100][i % 3];
        let result = with(|chip| chip.bad_read = Some((i + 1, value)));
        let only_told = matches!(
            offset,
            0x200 | 0x12006c | 0x100ec0 | 0x100800 | 0x20204
                ..=0x20214 | 0x1221fc | 0x1241fc | 0x41a610
        );
        let asked_again = matches!(offset, 0x40910c | 0x41a10c) && i < access;
        if only_told || asked_again {
            passed(&result);
            continue;
        }
        ended += 1;
        failed(&result, "");
        has(
            &result.0,
            &format!("at {offset:#08x} does not answer, it reads {value:#010x}"),
        );
    }
    assert!(ended > 50, "{ended}");
}

#[test]
fn the_device_table_must_name_the_engine_we_know() {
    let table = |devices: &[u32], why: &str| {
        let result = with(|chip| chip.devices = devices.to_vec());
        failed(&result, why);
        assert_eq!(writes(&result.0), 0);
    };
    let good = [0x8000_0020, 0xc040_000c, 0x0030_0000];
    let size = "the device table's size register reads";
    table(&[], size);
    table(&[0; 257], size);
    for value in [0x00d0_0001, 0x00d0_0003, 0x00d0_0000] {
        let result = with(|chip| chip.values.push((0x224fc, value)));
        failed(&result, size);
    }
    let none = "the device table: it has no graphics engine 0";
    table(&[0; 5], none);
    // Another type, and another number.
    table(&[0x8100_0020, 0xc040_000c, 0], none);
    table(&[0x8001_0020, 0xc040_000c, 0], none);
    table(
        &[good, good].concat(),
        "the device table: it has two graphics engines 0",
    );
    for cut in 1..3 {
        table(&good[..cut], "the device table: its last device is cut off");
    }
    table(
        &[0x8000_0020, 0xc040_000c, 0x8030_0000, 0],
        "the device table: a device has too many rows",
    );
    // Not an engine, one row only, and other reset numbers.
    for second in [
        0x8040_000c,
        0xc040_0001,
        0xc040_000b,
        0xc040_000d,
        0xc040_0020,
        0xc040_00ff,
    ] {
        table(
            &[0x8000_0020, second, 0x0030_0000],
            &format!("graphics engine 0 has the rows 0x80000020 {second:#010x} 0x00300000, wanted"),
        );
    }
    table(
        &[0x20],
        "graphics engine 0 has the rows 0x00000020 0x00000000",
    );
    // The table may be full, and the engine its last.
    let mut full = vec![0; 253];
    full.extend(good);
    passed(&with(|chip| chip.devices = full));
}

#[test]
fn a_stopped_engine_clock_ends_it_before_the_first_write() {
    for (value, runs) in [
        (0, true),
        (1, true),
        (2, false),
        (3, true),
        (0xa_2602, false),
    ] {
        let result = with(|chip| chip.values.push((0x20200, value)));
        if runs {
            passed(&result);
            continue;
        }
        failed(
            &result,
            "the graphics engine's clock is stopped: 0x020200 reads",
        );
        assert_eq!(writes(&result.0), 0);
        // All six were told.
        has(&result.0, &format!("engine clocks: {value:#x} 0xa2610"));
    }
    // Another engine's may stand still.
    passed(&with(|chip| chip.values.push((0x20204, 2))));
}

#[test]
fn what_is_only_told_ends_nothing() {
    let result = with(|chip| chip.values.push((0x100ec0, 3)));
    passed(&result);
    has(&result.0, "NOTE: they should agree in their last 5 bits");
    let result = with(|chip| chip.others_change = 0x40);
    passed(&result);
    has(&result.0, "NOTE: others than ours have changed");
    let result = with(|chip| chip.keeps_wrong.push((0x1140, 1 << 28)));
    passed(&result);
    has(
        &result.0,
        "NOTE: bus error enables reads 0x8c0001fc, wanted 0x9c0001fc. Going on",
    );
}

#[test]
fn a_page_address_that_is_not_kept_ends_it_at_once() {
    for (offset, count) in [(0x100c10, 2), (0x100cc8, 3), (0x100ccc, 4)] {
        for bit in [0, 1, 13, 31] {
            let result = with(|chip| chip.keeps_wrong.push((offset, 1 << bit)));
            failed(&result, "");
            has(&result.0, &format!("at {offset:#08x} reads"));
            assert_eq!(writes(&result.0), count);
        }
    }
    for (bit, matters) in [(0, true), (16, true), (5, false)] {
        let result = with(|chip| chip.keeps_wrong.push((0x400500, 1 << bit)));
        if matters {
            failed(&result, "channel access at 0x400500 reads");
            // Nothing of the lists.
            assert_eq!(writes(&result.0), 9);
        } else {
            passed(&result);
        }
    }
}

#[test]
fn every_wait_has_its_limit() {
    type Set = fn(&mut Chip, u32);
    // The last number of reads in vain that is still good, and how many
    // writes were made if it takes longer.
    let waits: [(Set, u32, &str, usize); 9] = [
        (
            |c, n| c.delays.engine_off = n,
            99,
            "engine enables at 0x000600",
            5,
        ),
        (|c, n| c.delays.gpc = n, 9, "reset of GPC 0 at 0x502610", 7),
        (
            |c, n| c.delays.engine_on = n,
            99,
            "engine enables at 0x000600",
            8,
        ),
        (
            |c, n| c.delays.answers[0] = n,
            99,
            "FECS memory state at 0x40910c does not answer",
            8,
        ),
        (
            |c, n| c.delays.answers[1] = n,
            99,
            "GPCCS memory state at 0x41a10c does not answer",
            8,
        ),
        // The read that was answered first counts, too.
        (
            |c, n| c.delays.data[0] = n,
            500,
            "FECS memory state at 0x40910c did not",
            591,
        ),
        (
            |c, n| c.delays.code[0] = n,
            500,
            "FECS memory state at 0x40910c did not",
            591,
        ),
        (
            |c, n| c.delays.data[1] = n,
            500,
            "GPCCS memory state at 0x41a10c did not",
            591,
        ),
        (
            |c, n| c.delays.code[1] = n,
            500,
            "GPCCS memory state at 0x41a10c did not",
            591,
        ),
    ];
    for (set, last, why, count) in waits {
        for reads in [0, last] {
            passed(&with(|chip| set(chip, reads)));
        }
        for reads in [last + 1, u32::MAX] {
            let result = with(|chip| set(chip, reads));
            failed(&result, why);
            assert_eq!(writes(&result.0), count, "{why}");
        }
    }
}

#[test]
fn the_wait_for_idle_takes_a_second_at_most_and_looks_at_the_temperature() {
    let good = with(|chip| chip.delays.idle = 8000);
    passed(&good);
    let text = good.0.text();
    let (_, took) = text.split_once("idle after ").unwrap();
    let took: u64 = took.split(' ').next().unwrap().parse().unwrap();
    assert!((800_000..900_000).contains(&took), "{took}");
    let never = with(|chip| chip.delays.idle = u32::MAX);
    failed(
        &never,
        "graphics engine status at 0x400700 did not get there in time: it reads 0x11, wanted 0x0 \
         in the bits 0x1",
    );
    for (board, _) in [good, never] {
        for pair in board.boundaries.windows(2) {
            assert!(pair[1] - pair[0] <= SECOND / 10, "{pair:?}");
        }
    }
}

const SYS: [u32; 3] = [1 << 8, 0, 0];
const GPC: [u32; 3] = [0, 1, 0];
const BUS: [u32; 3] = [0, 0, 1 << 3];

#[test]
fn a_refused_write_fails_the_step_after_all_lists() {
    for (i, list) in regs::LISTS.iter().enumerate() {
        for flags in [SYS, GPC, BUS, [1 << 16, 0, 0]] {
            let (address, _) = entries(list)[2];
            let result = with(|chip| chip.refuse.push((address, flags)));
            failed(&result, "the GPU refused a write or had a bus error");
            // 9 before the lists; and one to clear the flag.
            assert_eq!(writes(&result.0), 9 + 582 + 1);
            for (j, other) in regs::LISTS.iter().enumerate() {
                let count = other.bytes / 8;
                let answer = if i == j { "yes" } else { "no" };
                let line = format!("list {}: {count} written, refused: {answer}", other.id);
                has(&result.0, &line);
            }
            has(&result.0, "582 writes from the lists, refused: yes");
            has(&result.0, "memory cleared after");
            let [ring, gpcs, bus] = flags;
            has(
                &result.0,
                &format!("ERROR FLAGS: ring {ring:#x} {gpcs:#x}, bus {bus:#x}"),
            );
            let named = format!(
                "refused {address:#x}, code 0xbadf4100: list {}, entry 2",
                list.id
            );
            let known = flags == SYS || flags == GPC;
            assert_eq!(result.0.text().contains(&named), known);
        }
    }
    // In two lists: seen both times, because the flag was cleared between.
    let result = with(|chip| {
        for list in [0, 3] {
            chip.refuse.push((entries(&regs::LISTS[list])[1].0, SYS));
        }
        chip.delays.acknowledge = 99;
    });
    failed(&result, "the GPU refused");
    has(&result.0, "list 48: 133 written, refused: yes");
    has(&result.0, "list 50: 75 written, refused: no");
    has(&result.0, "list 51: 4 written, refused: yes");
}

#[test]
fn a_fault_of_the_ring_ends_the_lists() {
    for bit in 0..5 {
        let (address, _) = entries(&regs::LISTS[0])[0];
        let result = with(|chip| chip.refuse.push((address, [1 << bit, 0, 0])));
        failed(&result, "the register ring has a fault");
        has(&result.0, "list 48: 133 written, refused: yes");
        assert!(!result.0.text().contains("list 49"));
    }
}

/// Flags from before are told, cleared, and count for nothing.
#[test]
fn old_flags_and_those_of_the_reset_are_cleared_first() {
    let old: fn(&mut Chip) = |chip| chip.flags = [0x103, 1, 0x8000_0008];
    let by_reset: fn(&mut Chip) = |chip| chip.flags_by_reset = [0x100, 1, 8];
    for set in [old, by_reset] {
        let result = with(set);
        passed(&result);
        has(
            &result.0,
            "after the reset: NOTE: flags were set, and are cleared now",
        );
        has(&result.0, "582 writes from the lists, refused: no");
    }
    has(&with(old).0, "before: ring 0x103 0x1, bus 0x80000008");
}

#[test]
fn a_flag_that_stays_ends_it_because_refusals_cannot_be_seen() {
    let hidden = "the error flags cannot be cleared";
    for i in 0..3 {
        let mut flags = [0; 3];
        flags[i] = 1 << 8;
        // From the start: not one entry of the lists is written.
        let result = with(|chip| (chip.flags, chip.flags_stay) = (flags, flags));
        failed(&result, hidden);
        has(&result.0, "refused writes can no longer be seen");
        assert_eq!(writes(&result.0), 9);
        // From list 49 on.
        let result = with(|chip| {
            chip.flags_stay = flags;
            chip.refuse.push((entries(&regs::LISTS[1])[0].0, flags));
        });
        failed(&result, hidden);
        assert!(!result.0.text().contains("list 50"));
    }
    // The command is never done.
    let result = with(|chip| {
        chip.flags = SYS;
        chip.delays.acknowledge = u32::MAX;
    });
    failed(&result, hidden);
}

/// Told to stop at any moment of the step, or out of time.
#[test]
fn it_stops_when_told_and_ends_as_it_must() {
    let (board, _) = go(|_| {});
    let end = board.chip.borrow().time;
    // Where step 3 begins: right after the last look of step 2.
    let (board, _) = go(|board| board.region = None);
    let start = board.chip.borrow().time;
    assert!(start < end);
    let mut kinds = [0; 2];
    for i in 0..40 {
        let stop = start + (end - start) * i / 40;
        let result = go(|board| board.stop_at = Some((stop, Reason::TooHot)));
        // Before the step's first look, or after its last.
        if !result.0.text().contains("GPU step 3 of 3 FAILED") {
            continue;
        }
        failed(&result, "told to stop: the chip is too hot");
        kinds[usize::from(writes(&result.0) > 0)] += 1;
    }
    assert!(kinds[0] > 0 && kinds[1] > 10, "{kinds:?}");

    // 5 s are over somewhere in the lists.
    let result = go(|board| board.boundary_takes = SECOND * 11 / 100);
    failed(&result, "it took longer than 5000 ms");
    assert!(writes(&result.0) > 9);
}

#[test]
fn a_write_beside_the_gpus_memory_switches_off_whenever_it_happens() {
    let (board, _) = go(|_| {});
    let all = board.chip.borrow().reads_and_writes;
    let first = all - accesses(&board).len();
    for (i, at) in (first + 1..=all).step_by(97).chain([all]).enumerate() {
        let mut place = 0;
        let (board, end) = go(|board| {
            let region = board.region.as_ref().unwrap();
            let (start, end) = region.span();
            let after = region.base() + region::SIZE;
            place = [start, region.base() - 1, after, end - 1][i % 4];
            board.chip.borrow_mut().stray = Some((at, place));
        });
        assert_eq!(end, STRAY);
        let line = format!("GPU step 3 of 3 FAILED: a guard band has changed, first at {place:#x}");
        has(&board, &line);
        assert!(!board.text().contains("step 3 of 3 done"));
        assert_eq!(board.events().last(), Some(&Flushed));
    }
}

#[test]
fn nothing_of_step_3_is_touched_without_all_it_needs() {
    let untouched = |change: &dyn Fn(&mut Orin), why: &str| {
        let result = go(|board| change(board));
        failed(&result, why);
        assert!(accesses(&result.0).is_empty());
    };
    untouched(&|board| board.netlist = None, "the firmware file NETC_img");
    untouched(&|board| board.region = None, "there is no memory set aside");
    untouched(
        &|board| {
            let region = board.region.as_mut().unwrap();
            region.take(region::SIZE - 8192, 4096).unwrap();
        },
        "there is no memory set aside",
    );
    untouched(
        &|board| board.chip.borrow_mut().values.push((0x820c1c, 0)),
        "the GPU has 2 GPCs, and this step knows only one",
    );
    untouched(
        &|board| board.netlist = Some(&[]),
        "the netlist file: 0 bytes long",
    );
    // The very last entry of the last list, and one that holds an address.
    for address in [0x20c, 0x4181d8, 0x409100] {
        let mut bad = good();
        let place = entry(&bad, 51, 3);
        write(&mut bad, place, address);
        let bad: &'static [u8] = bad.leak();
        untouched(
            &|board| board.netlist = Some(bad),
            "the netlist file: list 51, entry 3: not a register that this list may write",
        );
    }
}

#[test]
fn step_3_does_not_start_after_a_failure_before_it() {
    let refused = go(|board| {
        let power = (66, 1, Treatment::Refuse(-13));
        board.chip.borrow_mut().treatments.push(power);
    });
    let no_fuse = with(|chip| chip.values.push((0x820434, 0)));
    for (board, end) in [refused, no_fuse] {
        assert_eq!(end, End::RunOn);
        has(&board, "GPU step 2 of 3 FAILED");
        assert!(!board.text().contains("GPU step 3"));
    }
}

/// The list holds, and the two steps do not share theirs.
#[test]
fn step_3_may_touch_only_its_own_list() {
    let mut offsets: Vec<_> = regs::STEP_3.iter().map(|r| r.offset()).collect();
    offsets.sort();
    let mut wanted = vec![
        0x0224fc, 0x022800, 0x12004c, 0x120058, 0x12005c, 0x12006c, 0x1100, 0x1140, 0x200, 0x600,
        0x20200, 0x100c10, 0x100cc8, 0x100ccc, 0x100800, 0x100ec0, 0x41a610, 0x502610, 0x40910c,
        0x41a10c, 0x400500, 0x400700, 0x1221fc, 0x1241fc, 0x122120, 0x12212c, 0x124120, 0x12412c,
    ];
    wanted.sort();
    assert_eq!(offsets, wanted);
    let mut written: Vec<_> = regs::STEP_3
        .iter()
        .filter(|r| r.may_write())
        .map(|r| r.offset())
        .collect();
    written.sort();
    assert_eq!(
        written,
        [0x600, 0x1100, 0x1140, 0x12004c, 0x400500, 0x41a610]
    );

    let last = regs::DEVICE_ROWS.row(255).unwrap();
    assert_eq!(last.offset(), 0x022bfc);
    assert!(regs::DEVICE_ROWS.covers(&last) && !last.covers(&regs::DEVICE_ROWS));
    assert_eq!(regs::DEVICE_ROWS.row(256), None);
    assert_eq!(regs::ENGINE_CLOCKS.row(6), None);
    assert!(!regs::ENGINE_CLOCKS.covers(&last));
    assert!(regs::RING_ERROR.covers(&regs::RING_ERROR));
    assert!(!regs::RING_ERROR.covers(&regs::RING_ERROR_GPCS));
}
