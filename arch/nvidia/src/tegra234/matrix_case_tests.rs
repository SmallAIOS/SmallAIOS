// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Cases 2 and 3 of step 9 on the simulated board: launches that use the places
//! of others again, and weights in high memory. The numbers of the board are
//! those of `matrix_tests.rs`.

use alloc::{boxed::Box, format, string::String, vec, vec::Vec};

use super::copy_simulator::{Copy, EVER};
use super::copy_tests::each_of;
use super::first_context_tests::our_files;
use super::matrix::{Case, MOST_ROWS, SHAPES};
use super::matrix_run::{minute_is_over, shape_in_round, task_of_minute, MOST_OF_MINUTE, ROUND};
use super::matrix_tests::{
    bells, failed, go, has, no_long_gap, prepare, step_9, text, Result9, BEFORE, DOORBELL, FIRST,
    UNKNOWN,
};
use super::region::tests::{lend, unmap, window};
use super::simulator::Event::{self, Read, Said, Wrote};
use super::simulator::{Chip, Orin, Treatment};
use super::steps::{go_through, run, End};
use super::vector_simulator::{Fault, Kernels, Part, Program, Slip};
use smallaios_kernel::work_gate::Reason;

/// Launches of case 1, which case 2 begins with, and those of step 8.
const FIRST_PART: usize = 41;
const EARLIER: usize = BEFORE + FIRST_PART;
const MINUTE: &str = "with the minute of matrix products: ";
const HIGH: &str = "with the matrix products from high memory: ";

fn change_host(board: &mut Orin, change: impl FnOnce(&mut Copy) + 'static) {
    let change = |chip: &mut Chip| change(chip.copy.as_mut().unwrap());
    board.chip.borrow_mut().at_step_7 = Some(Box::new(change));
}

fn change_kernels(board: &mut Orin, change: impl FnOnce(&mut Kernels) + 'static) {
    change_host(board, |host| change(&mut host.kernels));
}

/// Case 2 for some simulated seconds. The memory is made slow, so that these
/// are some hundred launches and not ten thousands.
fn minute(seconds: u64, rows: u32, faults: Vec<(usize, Fault)>, change: fn(&mut Orin)) -> Result9 {
    go(|board| {
        board.case = Case::Minute;
        board.most_rows = rows;
        board.matrix_seconds = seconds;
        change_kernels(board, move |kernels| {
            // About 8 ms for each.
            kernels.bytes_each = u64::from(rows) / 4;
            let of_minute = |(number, fault)| (EARLIER + number, fault);
            kernels.faults = faults.into_iter().map(of_minute).collect();
        });
        change(board);
    })
}

#[track_caller]
fn passed((board, end): &Result9, launches: usize, equal: usize) {
    assert_eq!(*end, Ok(true), "{}", text(board));
    has(
        board,
        &format!("THE MATRIX PRODUCT IS RIGHT: {launches} of {launches}, bits equal in {equal} of {launches}. "),
    );
    has(board, "GPU step 9 of 9 done");
    let all = board.text();
    assert!(
        !all.contains("FAILED") && !all.contains("has failed"),
        "{all}"
    );
    let chip = board.chip.borrow();
    assert_eq!(chip.flags, [0; 3]);
    let host = chip.copy.as_ref().unwrap();
    assert_eq!(host.doorbells, 2 + BEFORE + launches);
    drop(chip);
    no_long_gap(board);
}

/// One round is what Granite computes for one token: 28 layers with queries,
/// keys, values and so on, and the head of 100,352 words.
#[test]
fn a_round_is_one_token_of_granite() {
    assert_eq!(ROUND, 184);
    let bytes = |launch: usize| SHAPES[shape_in_round(launch)].weight_bytes();
    let all: usize = (0..ROUND).map(bytes).sum();
    let layer = 1024 * (1024 + 256 + 256 + 1024 + 4096 + 2048) * 2;
    assert_eq!(all, 28 * layer + 100_352 * 1024 * 2);
    assert_eq!(all, 704_643_072);
    let rows: Vec<u32> = (0..6)
        .map(|launch| SHAPES[shape_in_round(launch)].rows)
        .collect();
    assert_eq!(rows, [1024, 256, 256, 1024, 4096, 1024]);
    assert_eq!(SHAPES[shape_in_round(168)].rows, 6272);
    // Whoever reads the vector that was at this place before gets another one.
    for launch in 4..2000 {
        let (now, before) = (task_of_minute(launch), task_of_minute(launch - 4));
        assert_eq!(now.copy, before.copy);
        assert_ne!(now.vector, before.vector);
        assert!(now.vector < 4 && now.copy < Some(4));
    }
}

/// The minute lasts its 60 s by the clock. Launches as fast as the board's on
/// 2027-01-01 (120,000 in 46,165 ms) do not end it before, nor do ones that take
/// no time in the kernel and 250 us beside it; a clock that stands still does
/// not keep it going.
#[test]
fn the_minute_lasts_sixty_seconds_unless_there_are_too_many_launches() {
    let ends_after = |each: fn(usize) -> u64| {
        let number = (1..).find(|number| minute_is_over(each(*number), 60, *number));
        number.map(|number| (number, each(number)))
    };
    let (number, took) = ends_after(|number| number as u64 * 46_165_000 / 120_000).unwrap();
    assert!((60_000_000..60_001_000).contains(&took), "{took}");
    assert_eq!(number, 155_963);
    assert_eq!(ends_after(|n| n as u64 * 250), Some((240_000, 60_000_000)));
    assert_eq!(ends_after(|_| 0), Some((MOST_OF_MINUTE, 0)));
    // The mark of its last launch still counts on from the first one's.
    let number = super::vector::number;
    assert_eq!(number(EARLIER + MOST_OF_MINUTE), number(0) + 240_242);
}

/// More than 1022 launches: the ring goes round twice, and each place of a
/// launch is used at least four times.
#[test]
fn a_good_minute_uses_every_place_again() {
    let result = minute(9, 128, Vec::new(), |_| {});
    let board = &result.0;
    let count = bells(board);
    passed(&result, count, count);
    assert!(BEFORE + count > 1022 + 30, "{count}");
    let chip = board.chip.borrow();
    let launches = &chip.copy.as_ref().unwrap().kernels.launches[EARLIER..];
    for (number, (program, places, rows)) in launches.iter().enumerate() {
        assert_eq!((*program, *rows), (Program::Product, 128));
        let output = 0x1010_1000 + 0xa000 * ((FIRST_PART + number) as u64 % 2);
        let input = 0x100e_8000 + 0x2000 * (number as u64 % 4);
        assert_eq!(places[..], [0x1020_0000, input, output], "{number}");
    }
    drop(chip);
    let minute = count - FIRST_PART;
    let get = (2 + BEFORE + count) % 512;
    for line in [
        "GPU step 9: case 2, matrix products, 41 launches, then for 9 s the 184 launches of one \
         Granite token over and over, one at a time. Any failure switches the board off",
        "the largest shape: 10 of 10 right. ",
        // Case 1, then a look after 5 s and one at the end.
        "launches of the minute, ",
        "the minute: ",
        &format!("the minute: {minute} launches in 91"),
        &format!("bits equal to the CPU's in {minute}. "),
        &format!(
            "the 184 matrix products of a token, {} times: the kernels ",
            minute / 184
        ),
        &format!("it has read {get} entries of its ring\ncode, constants"),
        "clocks: GPC 0 306000000 Hz, GPUSYS 918000000 Hz, memory 204000000 Hz\n",
    ] {
        has(board, line);
    }
    let all = text(board);
    assert_eq!(all.matches(" launches of the minute, ").count(), 2);
    assert!(!all.contains("NOTE"), "{all}");
    // Whoever counts the looks at the power is told of its beginning and end.
    #[cfg(feature = "orin-rates")]
    assert_eq!(board.minutes, [(true, FIRST_PART), (false, count)]);
    // The PMU is looked after every 100 ms. Serial takes 87 us for each
    // character, and a heartbeat and a look at the sensor of 40 ms may come
    // between, so no more than 60 ms of lines may stand between two looks.
    let mut waited = 0;
    for event in step_9(board) {
        match event {
            Said(ref line) => waited += line.len() * 87,
            Read(offset) | Wrote(offset, _) if super::copy_tests::of_pmu(offset) => waited = 0,
            _ => {}
        }
        assert!(waited < 60_000, "{waited} us of lines: {event:?}");
    }
    // Nothing else of the GPU is touched than in case 1.
    let writes = step_9(board);
    let writes = writes
        .iter()
        .filter(|event| matches!(event, Wrote(offset, _) if !super::copy_tests::of_pmu(*offset)));
    assert_eq!(writes.count(), 4 * count + 7);
}

/// The hardware may write to a descriptor once it was used, as nobody has seen
/// it do on our board, and other bits are no failure in the minute either.
#[test]
fn what_is_only_told_in_a_minute() {
    let result = minute(1, 128, vec![(20, Fault::Number(100, 1))], |board| {
        let change = board.chip.borrow_mut().at_step_7.take().unwrap();
        board.chip.borrow_mut().at_step_7 = Some(Box::new(|chip: &mut Chip| {
            change(chip);
            chip.copy.as_mut().unwrap().kernels.writes_descriptors = true;
        }));
    });
    let count = bells(&result.0);
    passed(&result, count, count - 1);
    has(
        &result.0,
        "NOTE: launch 263, 128x1024: BITS DIFFER from the CPU's in 1 of 128 rows, first row 100. ",
    );
    has(&result.0, "NOTE: not one whole token in this time");
    has(&result.0, "have changed after their launch, in these words");
    // Slow memory, too few launches for a place to be used again.
    assert!(count < 200);
}

/// A GPU that sees a launch's memory as it was before: the reason for this case.
/// Each part of it is found, and named as far as it can be.
#[test]
fn old_memory_is_found() {
    // The last launch of a layer, 1024 rows and 2048 columns. The one before it
    // at this place was one of 256 rows.
    let number = 279;
    assert_eq!(shape_in_round(number % ROUND), 3);
    assert_eq!(shape_in_round((number - 248) % ROUND), 0);
    let launch = EARLIER + number + 1;
    let mark = 0x5a08_0000 + launch;
    let vector = task_of_minute(number - 4).vector;
    let cases = [
        (
            Part::Input,
            String::from("128 of 128 results are too far off, first row 0: "),
            format!("all of them are the right ones for vector {vector}"),
        ),
        (
            Part::Bank,
            String::from("128 of 128 results are too far off, first row 0: "),
            String::from("in 1 of 1 blocks"),
        ),
        (
            Part::Descriptor,
            String::from("256 of 512 results are too far off, first row 256: "),
            String::from("256 rows are wrong, in 2 of 4 blocks"),
        ),
        (
            Part::Commands,
            format!("its mark is {:#x}, wanted {mark:#x}", mark - 248),
            String::from("in the minute: "),
        ),
    ];
    each_of(&[0, 1, 2, 3], |case| {
        let (part, why, more) = &cases[case];
        // Only an old descriptor needs matrices of more than 128 rows.
        let rows = if *part == Part::Descriptor { 512 } else { 128 };
        let result = minute(8, rows, vec![(number, Fault::Stale(*part))], |_| {});
        failed_with(&result, &format!("{MINUTE}launch {launch}: {why}"));
        has(&result.0, more);
        has(
            &result.0,
            &format!("the last launch is number {launch} of {launch}. Its mark: 0x5a08",),
        );
        // By hand: 279 = 184 + 95, place 521 - 2 * 248, entry 523 - 512.
        has(
            &result.0,
            "in the minute: token 2, launch 96 of its 184, vector 0 at place 4 of 4. Its memory \
             is place 25, and its entry of the ring 11",
        );
        assert_eq!(bells(&result.0), launch - BEFORE);
    });
}

/// As [`failed`], for a reason of which only the beginning is known.
#[track_caller]
fn failed_with(result: &Result9, why: &str) {
    let all = text(&result.0);
    let wanted = format!("Step 9 has failed {why}");
    let line = all.lines().find(|line| line.starts_with(&wanted));
    let line = line.unwrap_or_else(|| panic!("no '{wanted}' in:\n{all}"));
    failed(result, &line["Step 9 has failed ".len()..]);
}

#[test]
fn other_failures_in_the_minute() {
    let long = "its mark did not come in 1000 ms. ";
    let cases = [
        (270, Fault::NeverEnds, long),
        (70, Fault::Mark(EVER, 0), long),
        (
            70,
            Fault::Error(0x50_4fb0, 0x17, false),
            "its mark did not come",
        ),
        (70, Fault::Nothing, "its mark is there, and no result. "),
        (
            70,
            Fault::Other(Slip::Row(3)),
            "1 of 128 results are too far off, first row 3: ",
        ),
        (
            70,
            // Its place is that of an odd launch: right behind the result.
            Fault::Stray(0x1010_b200, 1),
            "the memory beside the products changed, first at byte ",
        ),
    ];
    each_of(&cases, |(number, fault, why)| {
        let result = minute(8, 128, vec![(number, fault)], |_| {});
        let launch = EARLIER + number + 1;
        failed_with(&result, &format!("{MINUTE}launch {launch}: {why}"));
        assert_eq!(bells(&result.0), launch - BEFORE);
    });
    // Memory that no launch looks at: found by the look after five seconds or
    // at the end, and named.
    for (place, why) in [
        (0x100e_0004, "the vectors changed, first at byte 0x4"),
        (0x100e_c004, "the vectors changed, first at byte 0xc004"),
        (0x1020_0000, "the weights changed, first at byte 0x0"),
    ] {
        // The third place for a vector was read by this launch and is not
        // written again before the end.
        let result = minute(1, 128, vec![(9_999, Fault::Nothing)], |_| {});
        let last = bells(&result.0) - FIRST_PART - 1;
        let result = minute(1, 128, vec![(last, Fault::Stray(place, 1))], |_| {});
        let all = text(&result.0);
        assert!(all.contains(why), "{all}");
        assert_eq!(result.1, Err(UNKNOWN));
    }
}

/// The time of a doorbell of step 9 in this run, counted from 0.
fn time_of_bell(board: &Orin, number: usize) -> u64 {
    let chip = board.chip.borrow();
    let is_access = |event: &&Event| matches!(event, Read(_) | Wrote(..));
    let accesses = chip.events.iter().filter(is_access);
    let mut bells = accesses.zip(&chip.times).filter(|(e, _)| **e == DOORBELL);
    // Those of step 6, the marks of step 7, and step 8.
    let all = chip
        .events
        .iter()
        .filter(|event| **event == DOORBELL)
        .count();
    let first = all - chip.copy.as_ref().unwrap().doorbells + 2 + BEFORE;
    *bells.nth(first + number).unwrap().1
}

/// The work gate is asked before every doorbell, and the time has an end.
#[test]
fn the_minute_ends_when_the_board_says_so() {
    let good = minute(3, 128, Vec::new(), |_| {});
    let time = time_of_bell(&good.0, FIRST_PART + 100);
    let with = |change: &dyn Fn(&mut Orin)| {
        go(|board| {
            board.case = Case::Minute;
            board.most_rows = 128;
            board.matrix_seconds = 3;
            change_kernels(board, |kernels| kernels.bytes_each = 32);
            change(board);
        })
    };
    let result = with(&|board| board.refuse_at = Some((time, Reason::TooHot)));
    failed(
        &result,
        &format!("{MINUTE}no new work is accepted: the chip is too hot"),
    );
    // It ran at that time, so the next one is refused.
    assert_eq!(bells(&result.0), FIRST_PART + 101);
    has(&result.0, "its doorbell was not rung, ");
    let result = with(&|board| board.stop_at = Some((time, Reason::FanStopped)));
    failed(&result, &format!("{MINUTE}told to stop: the fan"));
    // The limit of all of step 9.
    let result = with(&|board| {
        board.matrix_seconds = 100;
        board.boundary_takes = 40_000;
        board.boundary_slow_from = time;
    });
    failed(&result, &format!("{MINUTE}it took longer than 90000 ms"));
}

/// Steps 1 to 9 with case 3 and so many tiles of 128 rows in the window.
fn high(tiles: u64, change: impl FnOnce(&mut Orin)) -> Result9 {
    lend(|region| {
        let mut board = Orin::with_context(region, our_files());
        prepare(&mut board);
        board.case = Case::Window;
        board.most_rows = 128;
        board.window = Some(window(tiles * 128 * 1024 * 2));
        change(&mut board);
        let end = go_through(&mut board, 9).map(|running| running.is_some());
        give_back(&mut board);
        (board, end)
    })
}

fn give_back(board: &mut Orin) {
    board.region = None;
    if let Some((start, end)) = board.window.take().map(|window| window.span()) {
        unmap(start, end - start);
    }
}

#[test]
fn every_byte_of_the_window_is_read_once() {
    let result = high(45, |_| {});
    passed(&result, 46, 46);
    let board = &result.0;
    let chip = board.chip.borrow();
    let launches = &chip.copy.as_ref().unwrap().kernels.launches[BEFORE..];
    assert_eq!(launches[0].1[0], 0x1020_0000);
    for (tile, (program, places, rows)) in launches[1..].iter().enumerate() {
        assert_eq!((*program, *rows), (Program::Product, 128));
        let tile = tile as u64;
        let wanted = [
            0x4000_0000 + tile * 0x4_0000,
            0x100e_0000 + 0x2000 * (tile % 4),
            0x1010_1000 + 0xa000 * ((tile + 1) % 2),
        ];
        assert_eq!(places[..], wanted, "{tile}");
    }
    for line in [
        "GPU step 9: case 3, matrix products with weights in high memory, 1 launch and then 45 \
         of 128x1024, one at a time. Any failure switches the board off",
        "ring the doorbell for product 1 of 46: a matrix of 128x1024 and a vector",
        "the weights in high memory: 45 of 45 right. ",
        "the weights in high memory: bits equal to the CPU's in 45 of 45. ",
        "the weights in high memory are as they were written, looked at in ",
        "it has read 249 entries of its ring\nthe weights in high memory are as",
    ] {
        has(board, line);
    }
    let all = board.text();
    assert!(all.contains("11796480 bytes of made-up weights in high memory, from 0x"));
    assert!(all.contains("the window with weights in high memory, read-only. Nobody could look"));
    assert!(!text(board).contains("NOTE"), "{}", text(board));
    drop(chip);
    // The window is filled before anything of the GPU was touched.
    let events = board.events();
    let is_line =
        |e: &Event| matches!(e, Said(line) if line.contains("of made-up weights in high"));
    let at = events.iter().position(is_line).unwrap();
    assert!(!events[..at]
        .iter()
        .any(|event| matches!(event, Read(_) | Wrote(..) | Event::Mapped)));
}

/// The real size: 675 MiB in 45 tiles of 7680 rows. By hand, since it needs so
/// much memory and, without optimization, minutes.
#[test]
#[ignore = "needs 700 MB and some minutes"]
fn the_whole_window() {
    let result = high(45 * 60, |board| {
        board.most_rows = MOST_ROWS;
    });
    passed(&result, 46, 46);
    has(&result.0, "1 launch and then 45 of 7680x1024, ");
    assert!(result.0.text().contains("707788800 bytes of made-up"));
}

#[test]
fn failures_with_weights_in_high_memory() {
    let faults = |faults: Vec<(usize, Fault)>| {
        move |board: &mut Orin| {
            change_kernels(board, |kernels| kernels.faults = faults);
        }
    };
    // One weight, one row, other weights of the window, no end.
    for (number, fault, part, why) in [
        (
            0,
            Fault::Other(Slip::Row(7)),
            FIRST,
            "1 of 128 results are too far off, first row 7",
        ),
        (
            5,
            Fault::Other(Slip::Row(7)),
            HIGH,
            "1 of 128 results are too far off, first row 7",
        ),
        (
            9,
            Fault::Other(Slip::Input(0x2000)),
            HIGH,
            "128 of 128 results are too far off",
        ),
        (
            9,
            Fault::Other(Slip::ByRows),
            HIGH,
            " of 128 results are too far off",
        ),
        (
            3,
            Fault::NeverEnds,
            HIGH,
            "its mark did not come in 1000 ms. ",
        ),
        (
            3,
            Fault::Nothing,
            HIGH,
            "its mark is there, and no result. ",
        ),
    ] {
        let result = high(12, faults(vec![(BEFORE + number, fault)]));
        let all = text(&result.0);
        let start = format!("Step 9 has failed {part}launch {}: ", BEFORE + number + 1);
        let line = all.lines().find(|line| line.starts_with(&start));
        let line = line.unwrap_or_else(|| panic!("{all}"));
        assert!(line.contains(why), "{line}");
        failed(&result, &line["Step 9 has failed ".len()..]);
        assert_eq!(bells(&result.0), number + 1);
        // Its answers are still there for the report.
        assert!(all.contains(", and before the launch it was 0x"), "{all}");
        assert!(!all.contains("no longer kept"), "{all}");
        // Also then somebody looks at all of it.
        has(
            &result.0,
            "the weights in high memory are as they were written",
        );
    }
    // A byte of a tile that no launch reads any more: only the sum sees it.
    let result = high(12, |board| {
        let (start, _) = board.window.as_ref().unwrap().span();
        let stray = Fault::StrayInMemory(start + 0x1_0000 + 0x15_0003, 4);
        change_kernels(board, move |kernels| {
            kernels.faults = vec![(BEFORE + 12, stray)];
        });
    });
    let all = text(&result.0);
    assert!(all.contains("bits equal to the CPU's in 12 of 12"), "{all}");
    let why = "a MiB of the weights in high memory changed, first at byte 0x100000";
    assert!(all.contains(why), "{all}");
    assert_eq!(result.1, Err(UNKNOWN));
    // The guards of the window.
    let result = high(12, |board| {
        let (_, end) = board.window.as_ref().unwrap().span();
        let stray = Fault::StrayInMemory(end - 0x1_0000, 1);
        change_kernels(board, move |kernels| {
            kernels.faults = vec![(BEFORE + 12, stray)];
        });
    });
    let all = text(&result.0);
    assert!(result.1.is_err() && all.contains("guard"), "{all}");
    // The limit of case 3, with looks at the temperature that take long.
    let good = high(45, |_| {});
    let from = time_of_bell(&good.0, 1);
    let result = high(45, |board| {
        board.boundary_takes = 90_000;
        board.boundary_slow_from = from;
    });
    has(&result.0, "it took longer than 30000 ms");
    assert_eq!(result.1, Err(UNKNOWN));
    // It ended while the CPU worked for the next matrix. The answers for the
    // last launch are gone then, and the report must not invent any.
    let all = result.0.text();
    let gone = "the CPU's answers for it are no longer kept: it was compared and right";
    assert!(all.contains(gone), "{all}");
    assert!(!all.contains("wanted 0x00000000 "), "{all}");
    assert!(!all.contains(", and before the launch it was "), "{all}");
}

/// Whatever the memory's rate is said to be, 204 MHz or one of its higher ones,
/// decides nothing in these cases either.
#[test]
fn the_rate_of_the_memory_is_only_told_here_too() {
    for (rate, line) in [
        (2_133_000_000_u32, "memory 2133000000 Hz"),
        (3_199_000_000, "memory 3199000000 Hz"),
    ] {
        let faster = move |board: &mut Orin| {
            let answer = Treatment::Answer([rate, 0]);
            let mut chip = board.chip.borrow_mut();
            chip.treat_in_step_6 = Some((22, 0x100_0000 | 31, answer));
        };
        let result = high(12, faster);
        passed(&result, 13, 13);
        has(&result.0, line);
        let result = go(|board| {
            board.case = Case::Minute;
            board.most_rows = 128;
            board.matrix_seconds = 1;
            change_kernels(board, |kernels| kernels.bytes_each = 100);
            faster(board);
        });
        let count = bells(&result.0);
        passed(&result, count, count);
        has(&result.0, line);
    }
}

/// Without the memory for them, step 8 is the last one.
#[test]
fn without_a_window_step_8_is_the_last() {
    lend(|region| {
        let mut board = Orin::with_context(region, our_files());
        prepare(&mut board);
        board.case = Case::Window;
        let end = run(&mut board, 9);
        give_back(&mut board);
        let all = board.text();
        assert_eq!(end, End::CutThePower, "{all}");
        assert!(all.contains(
            "NOTE: case 3 of step 9 needs memory for the weights, and there is none. Nothing \
             beyond step 8 is done"
        ));
        assert!(all.contains("GPU step 8 of 8 done"), "{all}");
        assert!(!all.contains("GPU step 9"));
    });
}

/// What goes wrong with the window before step 1 leaves the GPU alone.
#[test]
fn weights_that_do_not_get_there_start_nothing() {
    let nothing = |result: &Result9, why: &str| {
        let (board, end) = result;
        assert_eq!(*end, Err(End::RunOn));
        let all = board.text();
        let line = format!("No GPU step is done: {why}");
        assert!(all.contains(&line) && !all.contains("GPU step 1"), "{all}");
        let touched = |e: &Event| matches!(e, Read(_) | Wrote(..) | Event::Mapped);
        assert!(!board.events().iter().any(touched));
    };
    let mut place = 0;
    let result = high(12, |board| {
        place = board.window.as_ref().unwrap().span().0 + 0x1_0000 + 0x20_0000;
        let address = place + 77;
        board.chip.borrow_mut().strayed.push(address);
    });
    let why = format!(
        "the weights in high memory are not what was written, somewhere in the MiB from {place:#x} on"
    );
    nothing(&result, &why);
    let result = high(12, |board| board.stop_at = Some((0, Reason::TooHot)));
    nothing(&result, "told to stop: the chip is too hot");
}
