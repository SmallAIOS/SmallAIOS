// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The probe after step 6 on the simulated board.

use alloc::{format, string::String, vec::Vec};

use smallaios_kernel::work_gate::Reason;

use super::access::{Powered, Window};
use super::acr_tests::files;
use super::devices::only_to_read;
use super::probe::{parse_probe, MAX_PROBE_FILE};
use super::region::tests::lend;
use super::regs::{self, Unit};
use super::simulator::Event::{self, Announced, Read, Said, Wrote};
use super::simulator::{Chip, Orin, SECOND};
use super::steps::{ask_for_power_cut, run, Board, End, Failure, Going};

/// An error answer.
const NO: u32 = 0xbadf_1201;
/// The graphics engine's runlist, its first PBDMA and its channel 1.
const L0: u32 = 0xc0_0000;
const P0: u32 = 0x4_0000;
const C0: u32 = 0xc2_0004;

/// What the plan for step 7 asks for, group by group, written here once more.
fn groups() -> [Vec<u32>; 9] {
    let of_tpcs = |first: u32| (0..4).map(move |t| first + 0x800 * t);
    let of_sms = |first: u32| [first, first + 0x80].into_iter().flat_map(of_tpcs);
    let at = |base: u32, all: &[u32]| all.iter().map(|o| base + o).collect::<Vec<_>>();
    let mut errors = at(0x40_0000, &[0x108, 0x4000, 0x7020, 0x10_2c90]);
    errors.extend(of_tpcs(0x50_4508));
    errors.extend([0x50_4730, 0x50_4734].into_iter().flat_map(of_sms));
    let mut gpc = Vec::from([
        0x50_1424, 0x50_2c80, 0x50_2c84, 0x50_2c88, 0x50_2c8c, 0x50_2c98, 0x50_2c9c,
    ]);
    gpc.extend(of_tpcs(0x50_4500));
    let sm = [0x50_4700, 0x50_4708, 0x50_470c, 0x50_4738, 0x50_473c];
    [
        Vec::from([0x2_2430, 0x2_2434, 0x10_0cc4]),
        Vec::from([
            0x40_4170, 0x40_0088, 0x40_0080, 0x40_64c0, 0x41_980c, 0x41_be08, 0x41_9bd8, 0x41_9ba4,
            0x41_9c04, 0x50_4728, 0x50_472c,
        ]),
        at(
            L0,
            &[
                0x00, 0x04, 0x08, 0x10, 0x14, 0x28, 0x50, 0x54, 0x8c, 0x94, 0x100, 0x108, 0x200,
                0x220, 0x300,
            ],
        ),
        [
            at(P0, &[0x108, 0x148, 0x15c, 0xc0, 0xc8, 0xd0, 0xd8]),
            Vec::from([C0]),
        ]
        .concat(),
        errors,
        at(
            0x40_0000,
            &[
                0x604, 0x60c, 0x380, 0x384, 0x390, 0x110, 0x118, 0x144, 0x13c, 0x130, 0x138, 0x704,
                0x708, 0x70c, 0x710, 0x41b0, 0x4194, 0x4490, 0x4494, 0x4600, 0x5840, 0x5a14,
                0x6018, 0x7054, 0x8030,
            ],
        ),
        gpc,
        sm.into_iter().flat_map(of_sms).collect(),
        Vec::from([0x50_43f0, 0x40_9614, 0x41_a614]),
    ]
}

fn all() -> Vec<u32> {
    groups().concat()
}

/// These never.
const NEVER: [u32; 11] = [
    0x10_a168, 0x10_a16c, 0x40_9168, 0x40_916c, 0x41_a168, 0x41_a16c, 0x11_0600, 0x11_0604,
    0x11_0608, 0x11_060c, 0x11_0610,
];

fn values(chip: &mut Chip) -> &mut Vec<(u32, u32)> {
    &mut chip.copy.as_mut().unwrap().values
}

fn set(chip: &mut Chip, offset: u32, value: u32) {
    let values = values(chip);
    values.retain(|(known, _)| *known != offset);
    values.push((offset, value));
}

/// Everything up to the end of [`run`], with all registers answering.
fn go(change: impl FnOnce(&mut Orin)) -> (Orin, End) {
    lend(|region| {
        let mut board = Orin::with_copy(region, files());
        board.choice.probe = true;
        {
            let mut chip = board.chip.borrow_mut();
            for (number, offset) in all().into_iter().enumerate() {
                set(&mut chip, offset, 0x100 + number as u32);
            }
            set(&mut chip, L0 + 0x04, 0xc2_000b);
            set(&mut chip, L0 + 0x10, 0x8004_0000);
        }
        change(&mut board);
        let end = run(&mut board, 6);
        board.region = None;
        (board, end)
    })
}

fn with(change: impl FnOnce(&mut Chip)) -> (Orin, End) {
    go(|board| change(&mut board.chip.borrow_mut()))
}

const BEGINS: &str = "Now the probe: ";

/// What happened from the probe on.
fn events(board: &Orin) -> Vec<Event> {
    let events = board.events();
    let first = |e: &Event| matches!(e, Said(line) if line.starts_with(BEGINS));
    let start = events.iter().position(first).expect("no probe");
    events[start..].to_vec()
}

fn text(board: &Orin) -> String {
    let all = board.text();
    all[all.find(BEGINS).expect("no probe")..].into()
}

fn has(board: &Orin, wanted: &str) {
    let all = text(board);
    assert!(all.contains(wanted), "no '{wanted}' in:\n{all}");
}

/// What the probe has read for itself.
fn read(board: &Orin) -> Vec<u32> {
    let all = all();
    let events = events(board).into_iter();
    events
        .filter_map(|event| match event {
            Read(offset) if all.contains(&offset) => Some(offset),
            _ => None,
        })
        .collect()
}

/// Whatever the probe found: step 6 has passed, the board asks for the power
/// cut, nothing was written but flags and what the PMU needs, and nobody waited
/// long for the temperature monitor.
fn still_passed((board, end): &(Orin, End)) {
    assert_eq!(*end, End::CutThePower, "{}", text(board));
    assert!(!board.text().contains("FAILED"));
    let before = board.text();
    let before = &before[..before.find(BEGINS).unwrap()];
    assert!(before.contains("GPU step 6 of 6 done"));
    assert!(before.contains("watched for 120 of 120 s"));
    let events = events(board);
    for event in &events {
        match event {
            // The command of the ring, the bus errors, and of the PMU:
            // interrupts, where to read its log, how far, and its messages.
            Wrote(0x12_004c | 0x1100 | 0x10_a004 | 0x10_a1c0 | 0x10_a83c | 0x10_a4cc, _) => {}
            Wrote(offset, value) => panic!("{offset:#x} := {value:#x}"),
            Read(offset) => assert!(!NEVER.contains(offset)),
            _ => {}
        }
    }
    let begins = begins(board);
    let looks = board.boundaries.windows(2).filter(|pair| pair[1] >= begins);
    let longest = looks.map(|pair| pair[1] - pair[0]).max().unwrap();
    assert!(longest < SECOND / 10, "{longest} us:\n{}", text(board));
}

/// When the probe made its first access.
fn begins(board: &Orin) -> u64 {
    let access = |e: &&Event| matches!(e, Read(_) | Wrote(..));
    let after = events(board).iter().filter(access).count();
    let chip = board.chip.borrow();
    chip.times[chip.times.len() - after]
}

/// The same, counted from the PMU's start on.
fn age_at_begin() -> u64 {
    let (board, _) = go(|_| {});
    let start = |e: &Event| matches!(e, Wrote(0x10_b388, _));
    let events = board.events();
    let last = events.iter().rposition(start).expect("no start");
    let before = events[..last]
        .iter()
        .filter(|e| matches!(e, Read(_) | Wrote(..)))
        .count();
    let started = board.chip.borrow().times[before];
    begins(&board) - started
}

#[test]
fn it_reads_exactly_this_in_this_order() {
    let result = go(|_| {});
    still_passed(&result);
    let board = &result.0;
    assert_eq!(all().len(), 140);
    // Within a group a row comes as a whole: all TPCs of one register.
    assert_eq!(read(board), all());
    has(
        board,
        "The probe is done: 140 registers read, 0 gave an error answer",
    );
    let text = text(board);
    for (number, offset) in all().into_iter().enumerate() {
        let value = match offset {
            0xc0_0004 => 0xc2_000b,
            0xc0_0010 => 0x8004_0000,
            _ => 0x100 + number as u32,
        };
        let line = format!("probe {offset:#08x} ");
        let mut lines = text.lines().filter(|l| l.starts_with(&line));
        assert!(lines.next().unwrap().ends_with(&format!(": {value:#010x}")));
        assert_eq!(lines.next(), None);
    }
    for number in 1..=9 {
        assert!(text.contains(&format!(">> probe, group {number}, ")));
    }
}

/// If the chip stops at a read, the last line names the register, among eight
/// at most.
#[test]
fn a_line_names_each_register_before_it_is_read() {
    let (board, _) = go(|_| {});
    let mut line = String::new();
    for event in events(&board) {
        match event {
            Announced(next) => line = next,
            Read(offset) if all().contains(&offset) => {
                assert!(line.starts_with("probe, group "));
                assert!(line.contains(&format!(" {offset:#08x}")), "{line}");
                assert!(line.matches(" 0x").count() <= 8);
            }
            _ => {}
        }
    }
}

#[test]
fn nothing_answers() {
    let result = with(|chip| {
        for offset in all() {
            set(chip, offset, NO);
        }
    });
    still_passed(&result);
    let board = &result.0;
    // Without an answer nobody knows where the PBDMA and the channel are.
    let mut wanted = groups();
    wanted[3].clear();
    assert_eq!(read(board), wanted.concat());
    has(
        board,
        "The probe is done: 132 registers read, 132 gave an error answer",
    );
    has(
        board,
        "probe 0x404170 front end power mode: 0xbadf1201 NO ANSWER",
    );
    has(board, "group 4, its first PBDMA: LEFT OUT");
    has(board, "group 4, its channel 1: LEFT OUT");
    assert_eq!(board.chip.borrow().flags, [0; 3]);
}

/// The PBDMA is looked for only where the chip says it is, and it must be one
/// that we have registers for.
#[test]
fn where_the_pbdma_is_must_be_known() {
    for value in [0x0004_0000, 0x8004_0801, 0x8004_3006, 0x8004_1000] {
        let result = with(|chip| {
            for offset in groups()[3][..7].iter().map(|offset| offset + 0x800) {
                set(chip, offset, 0);
            }
            set(chip, L0 + 0x10, value);
        });
        still_passed(&result);
        let known = value == 0x8004_0801;
        let reads = |offset| {
            let read = |e: &Event| *e == Read(offset);
            events(&result.0).iter().any(read)
        };
        assert_eq!(reads(0x4_0908), known, "{value:#x}");
        assert!(!reads(P0 + 0x108));
        assert!(reads(C0));
        assert!(reads(0x41_a614));
    }
    let result = with(|chip| set(chip, L0 + 0x04, 0xc2_1000));
    still_passed(&result);
    assert!(!read(&result.0).contains(&C0));
}

/// The device table gives an error answer or no graphics engine.
#[test]
fn without_the_runlist_the_rest_is_still_read() {
    let result = with(|chip| chip.devices[2] = 0x00c0_1000);
    still_passed(&result);
    let mut wanted = groups();
    wanted[2].clear();
    wanted[3].clear();
    assert_eq!(read(&result.0), wanted.concat());
    has(
        &result.0,
        "group 3 and 4, the graphics engine's runlist: LEFT OUT",
    );
}

/// Flags after a refused read are cleared after each group, and those that stay
/// end the probe.
#[test]
fn flags_that_stay_end_it() {
    let at = |flags, stay| {
        with(|chip| {
            chip.flags_at = Some((0x40_4170, flags));
            chip.flags_stay = stay;
        })
    };
    for flags in [[0x100, 0, 0], [0, 1, 0], [0, 0, 8], [0x100, 1, 8]] {
        let result = at(flags, [0; 3]);
        still_passed(&result);
        assert_eq!(read(&result.0), all());
        assert_eq!(result.0.chip.borrow().flags, [0; 3]);

        let result = at(flags, flags);
        still_passed(&result);
        // The first eight of the second group, and what they said.
        assert_eq!(read(&result.0), all()[..11]);
        has(&result.0, "probe 0x419ba4 SM dispatch control: 0x0000010a");
        has(
            &result.0,
            "NOTE: the probe ended early, after 11 registers, 0 of them with an error answer: \
             the error flags cannot be cleared",
        );
        has(&result.0, "Step 6 has passed all the same");
    }
    // A fault of the ring itself.
    let result = at([1, 0, 0], [0; 3]);
    still_passed(&result);
    has(&result.0, "the register ring has a fault");
}

#[test]
fn the_pmu_is_served_meanwhile() {
    let begins = age_at_begin();
    let message = |bytes| {
        with(|chip| {
            let pmu = chip.pmu.as_mut().unwrap();
            pmu.late_messages.push((begins + SECOND / 2, bytes));
        })
    };
    let result = message([0x13, 8, 4, 0]);
    still_passed(&result);
    has(&result.0, "PMU says: (event of unit 0x13, 8 bytes)");
    assert_eq!(read(&result.0), all());
    // One that nobody expects ends the probe, and is no failure of step 6.
    let result = message([0x0a, 44, 0, 2]);
    still_passed(&result);
    has(&result.0, "NOTE: the probe ended early, ");
    has(
        &result.0,
        "not an answer to us (0xa 0x2c 0x0 0x2). Step 6 has passed",
    );
    // It may be closed for some time, and it may stop.
    let result = with(|chip| {
        let closed = &mut chip.pmu.as_mut().unwrap().closed;
        closed.push((begins + SECOND / 4, begins + SECOND));
    });
    still_passed(&result);
    assert_eq!(read(&result.0), all());
    let result = with(|chip| {
        let later = &mut chip.pmu.as_mut().unwrap().later;
        later.push((begins + SECOND / 2, 0x10_b388, 0x10));
    });
    still_passed(&result);
    has(&result.0, "it has halted. Step 6 has passed");
}

/// Then the board switches off, as after the watch.
#[test]
fn too_hot_meanwhile() {
    let begins = begins(&go(|_| {}).0);
    for after in [0, SECOND / 10, SECOND / 2, SECOND] {
        lend(|region| {
            let mut board = Orin::with_copy(region, files());
            board.choice.probe = true;
            let mut chip = board.chip.borrow_mut();
            for offset in all() {
                set(&mut chip, offset, 0);
            }
            drop(chip);
            board.stop_at = Some((begins + after, Reason::TooHot));
            assert_eq!(run(&mut board, 6), End::CutThePower);
            has(&board, "NOTE: the probe ended early, ");
            assert!(read(&board).len() < 140);
            // Nothing is read after that.
            let last = board.chip.borrow().times.last().copied().unwrap();
            assert!(last < begins + after + SECOND / 10);
            assert_eq!(
                ask_for_power_cut(&mut board),
                Err("too hot while NVIDIA's programs still run on the GPU")
            );
            board.region = None;
        });
    }
}

/// It is there only if somebody asked for it, and only after a pass.
#[test]
fn without_the_file_there_is_no_probe() {
    let result = go(|board| board.choice.probe = false);
    assert_eq!(result.1, End::CutThePower);
    let never_read = |board: &Orin| {
        assert!(!board.text().contains("probe"), "{}", board.text());
        let new = |e: &Event| matches!(e, Read(0x2_2430 | 0x40_4170 | L0 | C0 | 0x41_a614));
        assert!(!board.events().iter().any(new));
    };
    never_read(&result.0);
    // Step 6 failed.
    let result = with(|chip| chip.copy.as_mut().unwrap().marks[1].0 = u64::MAX);
    assert!(matches!(result.1, End::SwitchOff(_)));
    assert!(!result.0.text().contains(BEGINS));
    // Or the watch did.
    let result = with(|chip| {
        chip.pmu
            .as_mut()
            .unwrap()
            .closed
            .push((60 * SECOND, u64::MAX));
    });
    assert!(matches!(result.1, End::SwitchOff(_)));
    assert!(!result.0.text().contains(BEGINS));
    // With a limit of 5.
    lend(|region| {
        let mut board = Orin::with_copy(region, files());
        board.choice.probe = true;
        assert_eq!(run(&mut board, 5), End::CutThePower);
        never_read(&board);
        board.region = None;
    });
}

#[test]
fn the_file_for_the_probe() {
    for off in [None, Some(&b"0"[..]), Some(b"0\r\n")] {
        assert_eq!(parse_probe(off), Ok(false));
    }
    for on in [&b"1"[..], b"1\r\n", b" 1 "] {
        assert_eq!(parse_probe(Some(on)), Ok(true));
    }
    let long = [b' '; MAX_PROBE_FILE + 1];
    for wrong in [&b""[..], b"2", b"yes", b"11", &long] {
        assert!(parse_probe(Some(wrong)).is_err());
    }
}

/// Its registers are its own, and of the graphics engine's host it may write
/// nothing.
#[test]
fn its_list_is_its_own() {
    let on = |list: &[regs::Register], offset: u32| {
        let mut rows = list
            .iter()
            .flat_map(|register| (0..).map_while(|row| register.row(row)));
        rows.any(|row| row.offset() == offset)
    };
    let lists = [
        regs::STEP_2,
        regs::STEP_3,
        regs::STEP_4,
        regs::STEP_5,
        regs::STEP_6,
    ];
    let groups = groups();
    for offset in groups.iter().flatten() {
        assert!(on(regs::PROBE, *offset), "{offset:#x}");
    }
    for (number, group) in groups.iter().enumerate() {
        if ![2, 3].contains(&number) {
            for offset in group {
                assert!(!lists.iter().any(|list| on(list, *offset)), "{offset:#x}");
            }
        }
    }
    for offset in NEVER {
        assert!(!on(regs::PROBE, offset), "{offset:#x}");
    }

    let mut board = Orin::new();
    assert_eq!(run(&mut board, 2), End::RunOn);
    let chip = board.chip.clone();
    let gpu = board.map_window(&Powered::granted()).unwrap();
    let going = &mut Going::new(&mut board, 1000);
    let window = Window::identify(Powered::granted(), gpu, regs::STEP_2, going);
    let mut window = window.unwrap().0.for_probe();
    let before = chip.borrow().reads_and_writes;
    let first = regs::RUNLIST_CONFIG;
    // Not even a read before it is known where it is.
    assert!(window.read_unjudged(first).is_err());
    window.may_only_read(only_to_read(Unit::Runlist, first, regs::RUNLIST_STRIDE));
    for register in [
        regs::RUNLIST_OFF,
        regs::RUNLIST_EVENTS,
        regs::RUNLIST_PERMIT,
        regs::RUNLIST_WRITE_BACK,
    ] {
        let register = register.row(0).unwrap();
        assert_eq!(
            window.write_quietly(register, 0),
            Err(Failure::NotListed(register))
        );
    }
    assert_eq!(chip.borrow().reads_and_writes, before);
}
