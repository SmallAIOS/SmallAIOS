// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step 7 on the simulated board.

extern crate std;

use alloc::{boxed::Box, format, string::String, vec, vec::Vec};
use std::sync::OnceLock;

use smallaios_kernel::work_gate::Reason;

use super::acr_tests::files;
use super::context_lists::ContextLists;
use super::context_lists_tests::invented;
use super::context_simulator::{Answer, Engine};
use super::context_tests::{floorsweeping, PAIRS};
use super::copy::{Case, Choice};
use super::copy_simulator::{Copy, Place, C0, EVER, L0, P0};
use super::copy_tests::{each_of, of_pmu, of_table, FENCES, FLAGS};
use super::floorsweep::Step;
use super::region::tests::lend;
use super::regs;
use super::simulator::Event::{self, Announced, Read, Said, Wrote};
use super::simulator::{Chip, Orin, Treatment, SECOND};
use super::steps::{go_through, highest_step, run, End};

const UNKNOWN: End = End::SwitchOff("a GPU step failed after it had changed the GPU");
const STRAY: End = End::SwitchOff("a write outside the GPU's memory");
const DOORBELL: Event = Wrote(0xbb_0090, 1);

/// An error answer.
const NO: u32 = 0xbadf_5040;

pub(super) type Files = Vec<(&'static str, &'static [u8])>;
type Result7 = (Orin, Result<bool, End>);

/// Those of the steps before, with lists in the netlist that step 7 accepts.
pub(super) fn our_files() -> &'static Files {
    static FILES: OnceLock<Files> = OnceLock::new();
    FILES.get_or_init(|| {
        let mut all = files().clone();
        all[0].1 = Box::leak(invented().into_boxed_slice());
        all
    })
}

/// Steps 1 to 7 without the watch.
fn go(change: impl FnOnce(&mut Orin)) -> Result7 {
    lend(|region| {
        let mut board = Orin::with_context(region, our_files());
        change(&mut board);
        let end = go_through(&mut board, 7).map(|running| running.is_some());
        board.region = None;
        (board, end)
    })
}

/// The same with a change of the chip when step 7 begins.
fn with(change: impl FnOnce(&mut Chip) + 'static) -> Result7 {
    go(|board| board.chip.borrow_mut().at_step_7 = Some(Box::new(change)))
}

fn engine(change: impl FnOnce(&mut Engine) + 'static) -> Result7 {
    with(|chip| change(chip.engine.as_mut().unwrap()))
}

fn host(change: impl FnOnce(&mut Copy) + 'static) -> Result7 {
    with(|chip| change(chip.copy.as_mut().unwrap()))
}

fn text(board: &Orin) -> String {
    let all = board.text();
    let start = all.find("GPU step 7: ");
    all[start.unwrap_or_else(|| panic!("no step 7:\n{all}"))..].into()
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

fn step_7(board: &Orin) -> Vec<Event> {
    let mut events = board.events();
    let first = |e: &Event| matches!(e, Said(line) if line.starts_with("GPU step 7: "));
    let start = events.iter().position(first).expect("no step 7");
    events.split_off(start)
}

fn no_long_gap(board: &Orin) {
    let begins = {
        let chip = board.chip.borrow();
        let access = |e: &&Event| matches!(e, Read(_) | Wrote(..));
        let after = step_7(board).iter().filter(access).count();
        chip.times[chip.times.len() - after]
    };
    let looks = board.boundaries.windows(2).filter(|pair| pair[1] >= begins);
    let longest = looks.map(|pair| pair[1] - pair[0]).max().unwrap();
    assert!(longest < SECOND / 10, "{longest} us:\n{}", text(board));
}

#[track_caller]
fn passed((board, end): &Result7) {
    assert_eq!(*end, Ok(true), "{}", text(board));
    has(board, "THE COMPUTE CONTEXT WORKS: both marks are there. ");
    has(board, "GPU step 7 of 7 done");
    has_not(board, "FAILED");
    has_not(board, "has failed");
    let chip = board.chip.borrow();
    assert_eq!(chip.flags, [0; 3]);
    let host = chip.copy.as_ref().unwrap();
    assert_eq!((host.doorbells, &host.submits[..]), (2, &[2, 0][..]));
    drop(chip);
    no_long_gap(board);
}

#[track_caller]
fn passed_with(result: &Result7, note: &str) {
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

/// Failed for this reason, and for good: a report, one try to stop a channel
/// that the GPU knows, and nothing new for the engine or FECS.
#[track_caller]
fn failed_with((board, end): &Result7, why: &str, wanted: End) {
    has(board, &format!("Step 7 has failed {why}"));
    let reason = &why[why.find(": ").unwrap() + 2..];
    has(board, &format!("GPU step 7 of 7 FAILED: {reason}"));
    has_not(board, "THE COMPUTE CONTEXT WORKS");
    assert_eq!(*end, Err(wanted), "{}", text(board));
    let all = text(board);
    assert_eq!(all.matches("Step 7 has failed").count(), 1, "{all}");
    let report = &all[all.find("Step 7 has failed").unwrap()..];
    assert!(report.contains("flags left by step 7: ring"), "{all}");
    assert!(report.contains(">> read FECS and GPCCS, at 0x409800"));
    assert!(report.contains(">> read memory faults, at 0x100e60"));
    assert!(report.contains("0x10a0f4 PMU state: "));
    let last = all.lines().last().unwrap();
    assert!(last.ends_with("STILL ON appears: CUT THE POWER AT ONCE"));

    let events = step_7(board);
    let is_failure = |e: &Event| matches!(e, Said(line) if line.starts_with("Step 7 has failed"));
    let at = events.iter().position(is_failure).unwrap();
    let (before, after) = (writes(&events[..at]), writes(&events[at..]));
    let new = |(offset, _): &&(u32, u32)| {
        !matches!(
            *offset,
            // The flags, the flushes, no context, and what the stop writes.
            0x1100 | 0x12_004c | 0x7_0000 | 0x7_0010 | 0x40_9b00
        ) && ![C0, L0 + 0x94, L0 + 0x98].contains(offset)
            && !matches!(*offset, P0..0x4_1000)
    };
    assert_eq!(after.iter().find(new), None, "{all}");
    let known = before.contains(&(L0 + 0x88, 2));
    let was_off = before.contains(&(L0 + 0x88, 0));
    let stopped = after.contains(&(L0 + 0x98, 0));
    assert!(stopped || !known || was_off, "{all}");
    assert!(known || !stopped, "{all}");
    no_long_gap(board);
}

#[track_caller]
fn failed(result: &Result7, why: &str) {
    failed_with(result, why, UNKNOWN);
}

/// Nothing was written but what clears the error flags.
#[track_caller]
fn wrote_nothing(board: &Orin) {
    let writes = writes(&step_7(board));
    let mut others = writes.iter();
    let other = others.find(|(offset, _)| ![0x1100, 0x12_004c, 0xb8_1610].contains(offset));
    assert_eq!(other, None);
}

const LOOK: &str = "while it only looked. Nothing was changed in this step: ";
const ENGINE: &str = "with the first settings of the engine: ";
const TABLES: &str = "with the memory for the context and the reset of its state: ";
const BIND: &str = "with FECS's bind of the first context: ";
const STATE: &str = "with the engine's first state, lists 5, 4, 28 and 34: ";
const METHODS: &str = "with the start values of the methods, list 7: ";
const SAVE: &str = "with FECS's save of the first context, or its copy: ";
const CHANNEL: &str = "with the setup of channel and runlist: ";
const SUBMIT: &str = "with the submit of the channel: ";
const STOP: &str = "with the stop of the channel, after both marks: ";

/// Bundles as the ports get them: the value only if it is another one.
fn to_ports(ports: [u32; 3], all: impl Iterator<Item = (u32, [u32; 2], bool)>) -> Vec<(u32, u32)> {
    let [address_port, low, high] = ports;
    let (mut last, mut writes) = (None, Vec::new());
    for (address, value, is_long) in all {
        if last != Some(value) {
            writes.push((low, value[0]));
            if is_long {
                writes.push((high, value[1]));
            }
            last = Some(value);
        }
        writes.push((address_port, address));
    }
    writes
}

#[test]
fn a_good_run_writes_exactly_this() {
    let mut region_at = 0;
    let result = go(|board| region_at = board.region.as_ref().unwrap().base());
    passed_with(&result, "Error words not seen: 0. No kernel ran");
    has_not(&result.0, "Going on");
    has_not(&result.0, "still busy");
    let board = result.0;
    let writes = writes(&step_7(&board));

    let lists = ContextLists::parse(our_files()[0].1).unwrap();
    let registers = (0..561).map(|n| lists.registers.get(n).unwrap());
    let registers = registers.map(|entry| (entry.address(), entry.value()));
    let bundles = [0x40_0200, 0x40_0204, 0x40_020c];
    let list_4 = (0..935).map(|n| lists.bundles.get(n).unwrap());
    let list_4 = to_ports(
        bundles,
        list_4.map(|b| (b.address(), [b.value(), 0], false)),
    );
    let list_28 = (0..22).map(|n| lists.each_bundles.get(n).unwrap());
    let list_28 = to_ports(
        bundles,
        list_28.flat_map(|bundle| {
            // The last one only waits, so it is there once.
            let all = 0..if bundle.address() == 0xe100 { 1 } else { 64 };
            all.map(move |s| (bundle.address() | s << 20, [bundle.value(), 0], false))
        }),
    );
    let list_34 = (0..67).map(|n| lists.long_bundles.get(n).unwrap());
    let list_34 = to_ports(bundles, list_34.map(|b| (b.address(), b.halves(), true)));
    let list_7 = (0..1701).map(|n| lists.methods.get(n).unwrap());
    let list_7 = list_7.map(|m| (m.address() | 1 << 31, [m.value(), 0], false));
    let list_7 = to_ports([0x40_4488, 0x40_448c, 0], list_7);
    assert_eq!((list_28.len(), list_34.len()), (21 * 64 + 1 + 2, 67 + 4));

    // For our places: TPC 3 comes first, then 1, 2, 0.
    let of_places = [
        (0x50_5e08, 0),
        (0x50_0c1c, 0),
        (0x50_4e08, 1),
        (0x50_0c14, 1),
        (0x50_5608, 2),
        (0x50_0c18, 2),
        (0x50_4608, 3),
        (0x50_0c10, 3),
    ];
    let parts = floorsweeping(of_places, 0x0001_0203, 0x0001_0203);
    let units = |old: [u32; 4]| {
        let changed = parts.iter().filter_map(|step| match step {
            Step::Change {
                register,
                clear,
                set,
            } => Some((*register, *clear, *set)),
            Step::Write { .. } => None,
        });
        let changed = changed
            .zip(old)
            .map(|((r, clear, set), old)| (r, old & !clear | set));
        let written = parts.iter().filter_map(|step| match step {
            Step::Write { register, value } => Some((*register, *value)),
            Step::Change { .. } => None,
        });
        changed.chain(written).collect::<Vec<_>>()
    };
    let first = writes.iter().filter(|(offset, _)| *offset == 0x10_0cb8);
    let roots: Vec<_> = first.map(|(_, value)| value >> 4).collect();
    assert_eq!(roots.len(), 2);
    // Both sets of tables, the channel's second; the block of the first context
    // is given to FECS twice.
    let forget = |root: u32| {
        [
            (0x7_0000, 1),
            (0x10_0cb8, root << 4 | 2),
            (0x10_0cbc, 0x8000_0001),
        ]
    };
    let block = writes.iter().find(|(o, _)| *o == 0x40_9500).unwrap().1;
    assert_eq!(block >> 28, 0xb);
    let [low, high] = [0x80, 0x84].map(|at| writes.iter().find(|(o, _)| *o == L0 + at).unwrap().1);
    assert_eq!(low & 0xfff, 3);

    let wanted: Vec<(u32, u32)> = [
        vec![
            (0x40_0614, 0xf),
            (0x41_8880, 0x0200_0001),
            (0x41_8890, 0),
            (0x41_8894, 0),
            (0x41_88b0, 0),
        ],
        // The second and third page of the region, which step 3 gave the hub.
        [(0x41_88b4, 1), (0x41_88b8, 2)]
            .map(|(register, page)| (register, ((region_at >> 12) as u32 + page) << 4 | 3))
            .to_vec(),
        vec![(0x41_88ac, 0x4100_1402), (0x40_9c24, 0x7f_0003)],
        units([0x33f, 0x003d_07eb, 0x0030_03d2, 0x6f0]),
        forget(roots[0]).to_vec(),
        vec![
            (0x40_4170, 0x12),
            (0x40_9614, 0x10),
            (0x41_a614, 0x20),
            (0x40_9614, 0x110),
            (0x41_a614, 0xa20),
            (0x40_4170, 0x10),
            // The bits of an old answer go, the others stay.
            (0x40_9800, 0x7_d500),
            (0x40_9500, block),
            (0x40_9504, 3),
        ],
        registers.collect(),
        vec![
            (0x41_9eb4, 0xffff_ffff),
            (0x41_9ea8, 0x0781_eb60 | 0x0f85_eb64),
            (0x41_9eac, 0x1174),
            (0x40_0088, 0xf606_bfe7),
            (0x40_4154, 0),
            (0x40_4160, 0),
        ],
        PAIRS.to_vec(),
        vec![
            (0x41_980c, 0x10),
            (0x41_be08, 0x24),
            (0x40_64c0, 0x8040_0280),
        ],
        units([0x13f, 0x003d_17eb, 0x0030_0bd2, 0x6f0]),
        vec![(0x40_0088, 0xf600_bfe7), (0x40_0208, 0x8000_0000)],
        list_4,
        list_28,
        list_34,
        vec![
            (0x40_0208, 0),
            (0x40_0088, 0xf606_bfe7),
            (0x40_4154, 0x1800),
            (0x40_4160, 0x40),
        ],
        list_7,
        vec![
            (0x7_0000, 1),
            (0x40_9800, 0x7_d510),
            (0x40_9500, block),
            (0x40_9504, 9),
            (0x7_0000, 1),
            (0x7_0010, 1),
            (0x7_0000, 1),
            (0x40_9b00, 0),
        ],
        forget(roots[1]).to_vec(),
        vec![
            (L0 + 0x300, 0x8000_07ff),
            (L0 + 0x28, 0x64),
            (L0 + 0x80, low),
            (L0 + 0x84, high),
            (L0 + 0x88, 2),
            (C0, 2),
            (0xbb_0090, 1),
            (0xbb_0090, 1),
            (C0, 3),
            (L0 + 0x98, 0x0100_0001),
            (C0, 0xffff_ffff),
            (L0 + 0x88, 0),
            (0x7_0000, 1),
            (0x7_0010, 1),
            (0x7_0000, 1),
        ],
    ]
    .concat();
    for (number, (found, wanted)) in writes.iter().zip(&wanted).enumerate() {
        assert_eq!(found, wanted, "write {number}");
    }
    assert_eq!(writes.len(), wanted.len());
    let chip = board.chip.borrow();
    assert_eq!(chip.engine.as_ref().unwrap().asked, [3, 9]);
}

fn run_with(limit: u32, choice: Choice) -> (Orin, End) {
    lend(|region| {
        let mut board = Orin::with_context(region, our_files());
        board.choice = choice;
        if choice.case == Case::High {
            board.high = Some(super::region::tests::high());
        }
        let end = run(&mut board, limit);
        board.region = None;
        (board, end)
    })
}

#[test]
fn after_a_pass_the_gpu_is_watched_and_nothing_is_probed() {
    let mut choice = Choice::USUAL;
    choice.probe = true;
    for limit in [7, 99] {
        let (board, end) = run_with(limit, choice);
        assert_eq!(end, End::CutThePower, "{}", text(&board));
        has(
            &board,
            "GPU step 7 of 7 done\nNow the GPU is watched for 120 s",
        );
        has(
            &board,
            "watched for 120 of 120 s: guard bands and the 4 MiB",
        );
        has_not(&board, "Now the probe: ");
        let all = board.text();
        assert!(all.contains("NOTE: the probe comes only when step 6 is the last one."));
        no_long_gap(&board);
    }
}

/// Step 7 needs the memory of the usual copy.
#[test]
fn step_7_follows_only_case_1() {
    for case in [Case::NotCleaned, Case::High] {
        let mut choice = Choice::USUAL;
        choice.case = case;
        let (board, end) = run_with(7, choice);
        assert_eq!(end, End::CutThePower, "{}", board.text());
        let all = board.text();
        assert!(all.contains("NOTE: step 7 follows only case 1 of step 6. Nothing beyond step 6"));
        assert!(all.contains("GPU step 6 of 6 done"), "{all}");
        assert!(!all.contains("GPU step 7"));
        assert_eq!(
            [5, 6, 7, 99].map(|limit| highest_step(limit, choice)),
            [5, 6, 6, 6]
        );
    }
    let usual = Choice::USUAL;
    assert_eq!(
        [5, 6, 7, 99].map(|limit| highest_step(limit, usual)),
        [5, 6, 7, 10]
    );
}

/// A limit of 6 touches nothing of the graphics engine's host.
#[test]
fn a_limit_of_6_makes_no_context() {
    let (board, end) = run_with(6, Choice::USUAL);
    assert_eq!(end, End::CutThePower);
    assert!(!board.text().contains("GPU step 7"));
    let touched = board.events().into_iter().any(|event| match event {
        // Step 6 looks where the other runlists' channel tables are.
        Read(offset) if offset == L0 + 4 => false,
        Read(offset) | Wrote(offset, _) => offset == C0 || matches!(offset, L0..0xc0_0400),
        _ => false,
    });
    assert!(!touched);
}

#[test]
fn a_chip_that_is_not_ours_is_left_alone() {
    type Change = fn(&mut Chip);
    let cases: [(Change, &str); 27] = [
        (
            |chip| chip.engine.as_mut().unwrap().set(0x2_2430, 1),
            "the chip has 1 GPCs with 4 TPCs each, wanted 8 TPCs in all",
        ),
        (
            |chip| chip.engine.as_mut().unwrap().set(0x2_2434, 3),
            "the chip has 2 GPCs with 3 TPCs each",
        ),
        (
            |chip| chip.engine.as_mut().unwrap().set(0x50_0c30, 3),
            "0x500c30 TPCs of a PES: 0x00000003: step 5 has read other TPCs",
        ),
        (
            |chip| chip.engine.as_mut().unwrap().set(0x50_0c34, 0xb),
            "0x500c34 TPCs of a PES: 0x0000000b: step 5 has read other TPCs",
        ),
        (
            |chip| chip.engine.as_mut().unwrap().set(0x40_0100, 1 << 20),
            "0x400100 graphics engine interrupts: 0x00100000",
        ),
        (
            |chip| chip.engine.as_mut().unwrap().set(0x40_9818, 7),
            "0x409818 FECS error word: 0x00000007: it is not 0 any more",
        ),
        (
            |chip| chip.engine.as_mut().unwrap().set(0x40_9b00, 1),
            "0x409b00 FECS current context: 0x00000001: it is not 0 any more",
        ),
        (
            |chip| chip.engine.as_mut().unwrap().set(0x40_9c18, 1 << 22),
            "0x409c18 FECS interrupts for the host: 0x00400000",
        ),
        (
            |chip| chip.engine.as_mut().unwrap().set(0x40_9100, 0x10),
            "0x409100 FECS core: 0x00000010: the core has halted",
        ),
        (
            |chip| chip.engine.as_mut().unwrap().set(0x41_a100, 0x70),
            "0x41a100 GPCCS core: 0x00000070: the core has halted",
        ),
        (
            |chip| chip.engine.as_mut().unwrap().set(0x40_0700, 1),
            "graphics engine status at 0x400700 did not get there in 500 ms",
        ),
        (
            |chip| values(chip, 0x600, 0x5020_01c2),
            "the graphics engine",
        ),
        // Each engine beside it on its runlist: 12, 2 and 3 are the resets.
        (
            |chip| values(chip, 0x600, 0x1030),
            "an engine on the graphics engine's runlist is in reset: 0x000600 reads 0x1030, \
             wanted 0x100c of it",
        ),
        (|chip| values(chip, 0x600, 0x1034), "wanted 0x100c of it"),
        (|chip| values(chip, 0x600, 0x1038), "wanted 0x100c of it"),
        // Memory that is not ours.
        (
            |chip| values(chip, 0x10_0cc8, 0x1234_5673),
            "debug page for writes at 0x100cc8 reads 0x12345673 after a write, wanted 0x",
        ),
        (
            |chip| values(chip, 0x10_0ccc, 0),
            "debug page for reads at 0x100ccc reads 0x0 after a write, wanted 0x",
        ),
        (
            |chip| values(chip, 0x10_0ccc, 0x0800_0003),
            "debug page for reads at 0x100ccc reads 0x8000003 after a write, wanted 0x",
        ),
        (
            |chip| values(chip, L0 + 0x8c, 0x8000),
            "0xc0008c runlist submit, state: 0x00008000: a submit is still under way",
        ),
        (
            |chip| values(chip, L0 + 0x94, 1),
            "0xc00094 runlist off: 0x00000001: the runlist is off",
        ),
        (
            |chip| values(chip, L0 + 0x200, 0x2001),
            "its engine is not empty",
        ),
        (|chip| values(chip, C0, 2), "0xc20004 channel 1: 0x00000002"),
        (
            |chip| values(chip, P0 + 0x15c, 0x2001),
            "its PBDMA is not empty",
        ),
        (|chip| values(chip, L0 + 0x10, 0x4_0000), "PBDMA"),
        (|chip| values(chip, L0 + 0x04, 0xc2_0007), "channel"),
        (|chip| chip.devices[2] = 0x00c0_1000, "runlist"),
        (
            |chip| {
                let fast = Treatment::AnswerOn([409_000_000, 0]);
                chip.treat_in_step_6 = Some((22, 1 << 24 | 41, fast));
            },
            "the GPC 0 clock runs at 409000000 Hz",
        ),
    ];
    each_of(&cases, |(change, why)| {
        let result = with(change);
        failed(&result, LOOK);
        has(&result.0, why);
        wrote_nothing(&result.0);
    });
}

/// The table that our board printed on 2026-12-29, when step 7 ended because it
/// had expected one graphics engine. Nothing of the second one is touched, in
/// no step: neither its runlist nor its reset.
#[test]
fn the_board_has_two_graphics_engines() {
    let devices = [
        [0x8000_0040, 0xc040_000c, 0x00c0_0000],
        [0x8001_0040, 0xc040_0001, 0x00c0_0c00],
        [0x9300_000f, 0xc010_4002, 0x00c0_0001],
        [0x9301_0010, 0xc010_4003, 0x00c0_0002],
        [0x9302_0011, 0xc010_4004, 0x00c0_0400],
        [0x9303_0012, 0xc010_4005, 0x00c0_0800],
    ];
    let result = go(|board| {
        // The rest of its 20 rows is a device without an engine.
        let mut chip = board.chip.borrow_mut();
        assert_eq!(chip.devices[18..], [0x9400_0002, 0x0011_0000]);
        chip.devices.splice(..18, devices.into_iter().flatten());
    });
    passed(&result);
    // Step 6 prints them all, step 7 only the one that it takes.
    let printed = "device type 0, number 1: 0x80010040 0xc0400001 0x00c00c00, engine, reset 1, \
                   runlist 0xc00c00, its engine 0";
    assert!(result.0.text().contains(printed));
    has(&result.0, "taken: graphics engine 0, runlist at 0xc00000");
    let mut switched = 0;
    for event in result.0.events() {
        match event {
            Wrote(0x600, value) => {
                assert_eq!(value & !0x103c, 0, "another engine: {value:#x}");
                switched += 1;
            }
            Read(offset) | Wrote(offset, _) => {
                assert!(!matches!(offset, 0xc0_0c00..0xc0_1000), "{offset:#x}");
            }
            _ => {}
        }
    }
    assert_eq!(switched, 4);
}

/// Which table step 7 takes. What step 3 would refuse already comes later here.
#[test]
fn only_graphics_engine_0_is_taken() {
    type Change = fn(&mut Vec<u32>);
    // The second one may come first.
    let result = with(|chip| chip.devices[..6].rotate_left(3));
    passed_with(&result, "taken: graphics engine 0, runlist at 0xc00000");
    // Or not be there.
    let result = with(|chip| drop(chip.devices.drain(3..6)));
    passed_with(&result, "taken: graphics engine 0, runlist at 0xc00000");

    let not_one = "the device table: it does not have one graphics engine 0";
    let other = "the device table: its graphics engine 0 has other numbers than we know";
    let shared = "the device table: another graphics engine has the runlist or the reset of";
    let cases: [(Change, &str); 9] = [
        // Two of them, none, and only the second.
        (|rows| rows[3] = 0x8000_0040, not_one),
        (|rows| drop(rows.drain(..6)), not_one),
        (|rows| drop(rows.drain(..3)), not_one),
        // No engine, another reset, another place, two rows.
        (|rows| rows[1] = 0x8040_000c, other),
        (|rows| rows[1] = 0xc040_0001, other),
        (|rows| rows[2] = 0x00c0_0001, other),
        (
            |rows| {
                rows[1] = 0x4040_000c;
                rows.remove(2);
            },
            other,
        ),
        // The second one on the runlist of the first, or with its reset.
        (|rows| rows[5] = 0x00c0_0001, shared),
        (|rows| rows[4] = 0xc040_000c, shared),
    ];
    each_of(&cases, |(change, why)| {
        let result = with(move |chip| change(&mut chip.devices));
        failed(&result, LOOK);
        has(&result.0, why);
        wrote_nothing(&result.0);
    });
}

fn values(chip: &mut Chip, register: u32, value: u32) {
    let host = chip.copy.as_mut().unwrap();
    host.values.push((register, value));
}

/// What is no error, or only looks like one.
#[test]
fn what_our_board_said_is_no_error() {
    passed_with(
        &engine(|engine| engine.set(0x40_9c18, 1 << 21)),
        "NOTE: 0x409c18 FECS interrupts for the host: 0x00200000",
    );
    passed_with(
        &engine(|engine| engine.set(0x40_9100, 0x40)),
        "FECS core at 0x409100: 0x40. NOTE: not as in step 5. It runs",
    );
    // A bit that has no name.
    passed_with(
        &engine(|engine| engine.set(0x40_9c18, 1 << 2)),
        "NOTE: 0x409c18 FECS interrupts for the host: 0x00000004",
    );
    // All that may have been there before.
    passed_with(
        &engine(|engine| {
            for word in [0x40_4000, 0x40_7020, 0x50_2c90, 0x50_4508, 0x40_0108] {
                engine.set(word, 0x8000_0101);
            }
            engine.set(0x50_4730, 5);
        }),
        "before: 0x407020 ",
    );
}

#[test]
fn a_netlist_that_is_refused_changes_nothing() {
    let entry = |file: &[u8], region: u32| {
        let read = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap());
        let mut rows = (0..49).map(|row| 8 + 12 * row);
        read(rows.find(|at| read(*at) == region).unwrap() + 8) as usize
    };
    let mut bad = invented();
    let place = entry(&bad, 5);
    bad[place..place + 4].copy_from_slice(&0x0041_8880u32.to_le_bytes());
    let bad: &'static [u8] = Box::leak(bad.into_boxed_slice());
    let result = go(|board| board.netlist = Some(bad));
    failed(
        &result,
        &format!("{LOOK}the netlist file: region 5, entry 0: a register that this list may not"),
    );
    wrote_nothing(&result.0);
}

const NEVER: Answer = Answer {
    after: EVER,
    bits: 0,
};

const fn answer(bits: u32) -> Answer {
    Answer { after: 400, bits }
}

#[test]
fn fecs_and_the_bind() {
    let result = engine(|engine| {
        engine.bind = answer(0x20);
        engine.error = 7;
    });
    failed(
        &result,
        &format!(
            "{BIND}FECS refused to bind the first context: its answer is 0x7d520, its error word \
             0x7"
        ),
    );
    // Both bits: refused.
    let result = engine(|engine| engine.bind = answer(0x30));
    failed(&result, &format!("{BIND}FECS refused to bind the first"));

    let result = engine(|engine| engine.bind = NEVER);
    failed(
        &result,
        &format!(
            "{BIND}FECS did not answer in 2000 ms when asked to bind the first context: its \
             answer word is 0x7d500, its error word 0x0"
        ),
    );
    has(
        &result.0,
        "FECS, asked to bind the first context, says at last: 0x409800 FECS ready word: \
         0x0007d500",
    );
    let after = text(&result.0);
    let after = &after[after.find("Step 7 has failed").unwrap()..];
    assert!(after.contains(">> write 0x409b00: no context"));
    assert!(!after.contains("0x409504"));

    // The last answer after the end of the wait.
    let result = engine(|engine| {
        engine.bind = Answer {
            after: 2_400_000,
            bits: 0x10,
        }
    });
    failed(&result, &format!("{BIND}FECS did not answer in 2000 ms"));
    has(
        &result.0,
        "says at last: 0x409800 FECS ready word: 0x0007d510",
    );

    // Done, and a word that only counts with an event or a refusal.
    let result = engine(|engine| engine.error = 9);
    passed_with(&result, "NOTE: 0x409818 FECS error word: 0x00000009");
    passed(&engine(|engine| engine.bind.after = 1_900_000));
}

/// An answer that comes after the limit is no pass, however good it is.
#[test]
fn a_late_answer_is_no_pass() {
    // The wait ends with a look at the PMU, and one more for the answer.
    let late: Vec<_> = (0..40).map(|n| 1_999_600 + n * 20).collect();
    let found = std::sync::Mutex::new(0);
    each_of(&late, |after| {
        let result = engine(move |engine| engine.bind.after = after);
        if result.1.is_ok() {
            return passed(&result);
        }
        failed(&result, BIND);
        let all = text(&result.0);
        if all.contains("FECS ready word at 0x409800 got there too late, after 200") {
            *found.lock().unwrap() += 1;
        }
    });
    assert!(found.into_inner().unwrap() > 0);
}

#[test]
fn fecs_and_the_save() {
    let result = engine(|engine| engine.save = answer(2));
    failed(
        &result,
        &format!("{SAVE}FECS refused to save the first context: its answer is 0x7d512"),
    );
    let result = engine(|engine| engine.save = NEVER);
    failed(
        &result,
        &format!("{SAVE}FECS did not answer in 2000 ms when asked to save"),
    );
    has(
        &result.0,
        "FECS, asked to save the first context, says at last",
    );
    for (number, at) in [0xfc, 0x100, 0x1fc, 0x200, 0x2fc].into_iter().enumerate() {
        let result = engine(move |engine| engine.leaves_out = vec![number]);
        let why = format!("FECS left no mark at byte {at:#x} of the image");
        failed(
            &result,
            &format!("{SAVE}the memory of the context is not right: {why}"),
        );
    }
    let result = engine(|engine| engine.is_empty = true);
    failed(
        &result,
        &format!("{SAVE}the memory of the context is not right: FECS left marks in the image"),
    );
    passed_with(
        &engine(|engine| engine.goes_beyond = true),
        "NOTE: FECS has written behind the size that it gave, first at byte 0x7d500",
    );
    passed_with(
        &engine(|engine| engine.early_marks = 2),
        "NOTE: 2 of FECS's five marks are there already",
    );
}

/// The first, a middle and the last entry of each list, and what the engine is
/// left with.
#[test]
fn a_bundle_that_hangs_is_named() {
    let of_28 = 935 + 21 * 64;
    let cases = [
        (0, 4, 0),
        (400, 4, 400),
        // "Go idle", in the middle and at the end.
        (500, 4, 500),
        (934, 4, 934),
        (935, 28, 0),
        (935 + 64 + 63, 28, 1),
        (of_28, 28, 21),
        (of_28 + 1, 34, 0),
        (of_28 + 1 + 66, 34, 66),
    ];
    each_of(&cases, |(bundle, list, entry)| {
        let result = engine(move |engine| engine.hangs_at = Some(bundle));
        failed(
            &result,
            &format!(
                "{STATE}the engine hung in list {list} at entry {entry}, its last status is 0x5"
            ),
        );
        has(
            &result.0,
            &format!("it was writing list {list}, entry {entry}, or"),
        );
        has(
            &result.0,
            "limits still changed, going idle by itself still changed, way of the bundles still \
             changed. They stay so",
        );
    });
}

/// It hangs with a setting. Then no entry of a list is to blame.
#[test]
fn a_setting_that_hangs_ends_it() {
    for (register, why) in [
        (0x40_4800, STATE),
        (0x40_8004, STATE),
        (0x40_4488, METHODS),
        (0x40_64c0, STATE),
        (0x40_5b00, ENGINE),
        (0x40_9504, BIND),
    ] {
        let result = engine(move |engine| engine.hangs_with = Some(register));
        failed(
            &result,
            &format!("{why}graphics engine status at 0x400700 did not get there in 500 ms"),
        );
    }
}

/// Every kind of write, and in the lists the first.
#[test]
fn a_refused_write_ends_it() {
    let cases = [
        (0x40_0614, ENGINE, None),
        (0x41_8880, ENGINE, None),
        (0x41_8890, ENGINE, None),
        (0x41_88b4, ENGINE, None),
        (0x40_9c24, ENGINE, None),
        (0x41_9bd8, ENGINE, None),
        (0x40_5b00, ENGINE, None),
        (0x7_0000, TABLES, None),
        (0x10_0cb8, TABLES, None),
        (0x10_0cbc, TABLES, None),
        (0x40_4170, TABLES, None),
        (0x40_9614, TABLES, None),
        (0x41_a614, TABLES, None),
        (0x40_9800, BIND, None),
        (0x40_9500, BIND, None),
        (0x40_9504, BIND, None),
        (
            0x40_4800 + 4,
            STATE,
            Some("it was writing list 5, entry 560, or"),
        ),
        (0x41_9eb4, STATE, None),
        (0x41_9ea8, STATE, None),
        (0x40_0088, STATE, None),
        (0x40_4154, STATE, None),
        (0x40_8010, STATE, None),
        (0x40_0208, STATE, None),
        (0x40_0204, STATE, Some("it was writing list 4, entry 0, or")),
        (0x40_0200, STATE, Some("it was writing list 4, entry 0, or")),
        (
            0x40_020c,
            STATE,
            Some("it was writing list 34, entry 0, or"),
        ),
        (
            0x40_4488,
            METHODS,
            Some("it was writing list 7, entry 1700, or"),
        ),
        (
            0x40_448c,
            METHODS,
            Some("it was writing list 7, entry 1700, or"),
        ),
        (0x7_0010, SAVE, None),
        (0x40_9b00, SAVE, None),
        (L0 + 0x300, CHANNEL, None),
        (L0 + 0x28, CHANNEL, None),
        (L0 + 0x80, SUBMIT, None),
        (L0 + 0x88, SUBMIT, None),
        (C0, SUBMIT, None),
        (0xbb_0090, C1, None),
        (L0 + 0x98, STOP, None),
    ];
    each_of(&cases, |(register, why, note)| {
        let result = host(move |host| host.refuse = vec![register]);
        failed(&result, why);
        has(&result.0, "the GPU refused an access or had an error");
        if let Some(note) = note {
            has(&result.0, note);
        }
    });
}

/// Settings whose bits nobody has seen stick: told, and no more.
#[test]
fn a_setting_that_reads_back_otherwise_ends_nothing() {
    let cases = [
        (0x41_9bd8, 0x100, 0x700),
        (0x41_9ba4, 0x1000, 0x1800),
        (0x40_0080, 0x800, 0x800),
        (0x41_9c04, 0x2000, 0x2000),
        (0x41_980c, 0x10, 0x10),
        (0x41_be08, 4, 4),
        (0x40_64c0, 0x8000_0000, 0x8000_0000),
        (0x40_9b00, 1, 0xffff_ffff_u32),
    ];
    each_of(&cases, |(register, bits, mask)| {
        let result = host(move |host| host.stays = vec![(register, bits)]);
        passed_with(&result, &format!("at {register:#08x} reads 0x"));
        has(&result.0, &format!("in the bits {mask:#x}. Going on"));
    });
}

/// What the waits or the channel need must read back so.
#[test]
fn what_is_not_kept_ends_it() {
    let cases = [
        (0x40_9800, 0x10, BIND),
        (L0 + 0x300, 0x8000_0000, CHANNEL),
        (L0 + 0x28, 1, CHANNEL),
    ];
    each_of(&cases, |(register, bits, why)| {
        let result = host(move |host| host.stays = vec![(register, bits)]);
        failed(&result, why);
        has(&result.0, &format!("at {register:#08x} reads 0x"));
    });
}

const C1: &str = "with the first commands, the host's own mark: ";
const C2: &str = "with the second commands, the compute class and a mark: ";
const CHECKS: &str = "with the looks after both marks: ";
const LAST: &str = "with the last looks: ";

#[test]
fn the_two_marks() {
    let result = host(|host| host.marks[0].0 = EVER);
    failed(&result, &format!("{C1}mark C1 did not come in 1000 ms"));
    has(
        &result.0,
        "so commands were fetched, but the host left no mark. The compute class is not asked for",
    );
    has(&result.0, "stopped after ");
    has(
        &result.0,
        "The graphics engine is not put into reset: FECS runs in it",
    );
    let result = host(|host| host.marks[1].0 = EVER);
    failed(&result, &format!("{C2}mark C2 did not come in 1000 ms"));
    has(
        &result.0,
        "so the channel runs. The compute context was not loaded, the class is refused, or the \
         engine hangs",
    );
    for (which, why) in [(0, C1), (1, C2)] {
        let result = host(move |host| host.marks[which].1 = 1 << 9);
        failed(&result, &format!("{why}mark C{} is 0x", which + 1));
        passed(&host(move |host| host.marks[which].0 = 990_000));
    }
    let result = host(|host| host.refuses_class = true);
    failed(&result, &format!("{C2}the GPU reports a fault: 0x400100"));
    has(
        &result.0,
        "the last trapped method is 0x0 on subchannel 0, class error 0x0",
    );
}

/// An error that comes while the channel runs, and who finds it.
#[test]
fn a_fault_while_the_channel_runs() {
    // The marks come in time, but not before the first look for trouble.
    let cases = [
        (0x40_0100, 1 << 4, "refused method"),
        (0x40_0100, 1 << 19, ""),
        (0x40_0100, 1 << 20, ""),
        (0x40_0100, 1 << 21, ""),
        (P0 + 0x108, 1 << 24, ""),
        (P0 + 0x148, 1 << 31, ""),
        (0x10_0e60, 1, ""),
        (0x10_0e60, 1 << 16, ""),
        (L0 + 0x200, 1 << 30, ""),
    ];
    let cases: Vec<_> = cases.into_iter().flat_map(|c| [(0, c), (1, c)]).collect();
    each_of(&cases, |(stage, (register, bits, _))| {
        let result = host(move |host| {
            host.marks[stage].0 = 300_000;
            host.events = vec![(stage, 1000, register, bits)];
        });
        let why = [C1, C2][stage];
        failed(
            &result,
            &format!("{why}the GPU reports a fault: {register:#08x}"),
        );
        let took = text(&result.0);
        assert!(took.contains("wanted 0x"), "{took}");
    });
    // One right after the mark.
    let result = host(|host| host.events = vec![(1, 700, 0x40_0100, 1 << 20)]);
    failed(&result, C2);
    has(&result.0, "0x400100 graphics engine interrupts: 0x00100000");
}

/// Error words may take the pass away, if they are new and have answered.
#[test]
fn new_error_words_take_the_pass_away() {
    let words = [
        0x40_0108, 0x40_4000, 0x40_7020, 0x50_2c90, 0x50_4508, 0x50_4d08, 0x50_5508, 0x50_5d08,
    ];
    each_of(&words, |word| {
        let result = host(move |host| host.events = vec![(1, 650, word, 1 << 3)]);
        failed(
            &result,
            &format!("{CHECKS}the GPU reports a fault: {word:#08x}"),
        );
        // There before the channel: printed, no failure.
        passed_with(
            &engine(move |engine| {
                let old = engine.values[&word];
                engine.set(word, old | 1 << 3);
            }),
            &format!("before: {word:#08x} "),
        );
        // Not even with another one that never answers.
        let result = host(move |host| host.values = vec![(word, NO)]);
        passed_with(&result, "Error words not seen: 1. No kernel ran");
    });
    // That the unit reports errors is none.
    passed(&engine(|engine| engine.set(0x40_4000, 0)));
    passed(&with(|chip| {
        chip.engine.as_mut().unwrap().set(0x40_4000, 0);
        chip.copy.as_mut().unwrap().events = vec![(1, 650, 0x40_4000, 1 << 31)];
    }));
    // Those of the SMs are told, whenever they come.
    passed_with(
        &host(|host| host.events = vec![(1, 650, 0x50_4730, 5)]),
        "NOTE: 0x504730 ",
    );
    // FECS has corrected something, or not.
    passed_with(
        &host(|host| host.events = vec![(1, 650, 0x40_9c18, 1 << 21)]),
        "NOTE: 0x409c18 ",
    );
    let result = host(|host| host.events = vec![(1, 650, 0x40_9c18, 1 << 22)]);
    failed(
        &result,
        &format!("{CHECKS}the GPU reports a fault: 0x409c18"),
    );
}

/// Whatever the hub says about the slices now, the GPCs get a real count.
#[test]
fn the_cache_slices() {
    let slices = |board: &Orin| {
        let writes = writes(&step_7(board));
        writes.iter().find(|(o, _)| *o == 0x41_88ac).unwrap().1
    };
    let result = host(|host| host.values = vec![(0x10_0ec0, NO)]);
    passed_with(&result, "NOTE: taken from step 3: 0x100ec0 ");
    assert_eq!(slices(&result.0), 0x4100_1402);
    let result = host(|host| host.values = vec![(0x10_0ec0, 4)]);
    passed_with(&result, "0x00000004. NOTE: not as in step 3");
    assert_eq!(slices(&result.0), 0x4);
    // Neither then nor now.
    let result = go(|board| board.chip.borrow_mut().values.push((0x10_0ec0, NO)));
    failed(
        &result,
        &format!("{LOOK}memory unit's count of cache slices at 0x100ec0 does not answer"),
    );
    wrote_nothing(&result.0);
}

/// FECS may say in either instance block how it saved the state.
#[test]
fn the_kind_of_the_saved_state_is_no_stray() {
    let note = |name| format!("NOTE: in the instance block of {name} the bit for the kind");
    let result = engine(|engine| engine.sets_kind = true);
    passed_with(&result, &note("the first context"));
    has_not(&result.0, &note("the channel"));
    let stray = |bits| host(move |host| host.strays = vec![(1, 650, Place::Instance, 0x210, bits)]);
    let result = stray(8);
    passed_with(&result, &note("the channel"));
    has_not(&result.0, &note("the first context"));
    failed(
        &stray(0x10),
        &format!("{LAST}the memory of the context is not right: "),
    );
}

/// Mark C2 has said that it was idle. The bit may say otherwise without a
/// context.
#[test]
fn busy_after_the_second_mark_is_only_told() {
    let result = host(|host| host.events = vec![(1, 650, 0x40_0700, 1)]);
    passed_with(
        &result,
        "after mark C2: 0x400700 graphics engine status: 0x",
    );
    has(&result.0, "NOTE: still busy 5");
    has(&result.0, "0x40060c graphics engine status word: ");
    let result = host(|host| host.after_submit = vec![(0x40_0700, NO)]);
    passed_with(&result, "at 0x400700 does not answer");
    // An event in this wait still counts.
    let result = host(|host| {
        host.events = vec![(1, 650, 0x40_0700, 1), (1, 200_000, 0x40_0100, 1 << 21)];
    });
    failed(
        &result,
        &format!("{CHECKS}the GPU reports a fault: 0x400100"),
    );
}

#[test]
fn the_stop() {
    passed(&host(|host| host.leaves = [100_000, 199_000]));
    for leaves in [[EVER; 2], [40, EVER]] {
        let result = host(move |host| host.leaves = leaves);
        failed(
            &result,
            &format!("{STOP}the channel did not leave in 200 ms"),
        );
        has(&result.0, "NOT stopped after ");
        has(&result.0, "FECS runs in it");
    }
    let result = host(|host| host.at_preempt = Some((P0 + 0x108, 1 << 24)));
    failed(&result, &format!("{STOP}the GPU reports a fault: 0x040108"));
}

/// Whoever writes where nobody may, is found, and what it is.
#[test]
fn every_wrong_write_is_found() {
    let context = "the memory of the context is not right: ";
    let cases = [
        // The first image, the patches, the access map: nobody writes there.
        (Place::Seen(0x850_0040), "the context's "),
        (Place::Seen(0x801_0008), "write 2 of the 34"),
        (Place::Ring, "the context's "),
        (
            Place::Commands,
            "the first commands, byte 0x4: a method that",
        ),
        (Place::Runlist, "the context's "),
        (Place::Tables, "the context's page tables"),
    ];
    each_of(&cases, |(place, what)| {
        let result = host(move |host| host.strays = vec![(1, 650, place, 0, 0x10)]);
        failed(&result, &format!("{LAST}{context}"));
        has(&result.0, what);
    });
    // The channel's image, and its header, are theirs.
    for free in [
        0x810_0400, 0x800_0010, 0x802_0000, 0x804_0000, 0x820_0000, 0x840_0000,
    ] {
        passed(&host(move |host| {
            host.strays = vec![(1, 650, Place::Seen(free), 0, 0x10)];
        }));
    }
    // The first image after its save, by whatever wrote there.
    let result = with(|chip| {
        chip.copy.as_mut().unwrap().strays = Vec::new();
        chip.engine.as_mut().unwrap().strays = vec![(0x801_0004, 1)];
    });
    failed(&result, &format!("{SAVE}{context}write 1 of the 34"));
    // Methods that the host keeps, and something else in its buffer.
    let result = host(|host| host.on_save = vec![(Place::Buffer, 0, 3)]);
    failed(
        &result,
        &format!("{LAST}the memory of the channel is not right: its method buffer, byte 0x0"),
    );
    passed_with(
        &host(|host| host.on_save = vec![(Place::Buffer, 0x40, 3)]),
        "NOTE: the chip has written to the method buffer, first at byte 0x40",
    );
}

#[test]
fn a_write_beside_all_memory_counts_most() {
    let result = lend(|region| {
        let guard = region.span().0 + 64;
        let mut board = Orin::with_context(region, our_files());
        board.chip.borrow_mut().at_step_7 = Some(Box::new(move |chip: &mut Chip| {
            let host = chip.copy.as_mut().unwrap();
            host.strays = vec![(1, 650, Place::Memory(guard), 0, 1)];
        }));
        let end = go_through(&mut board, 7).map(|running| running.is_some());
        // The test's memory is used again.
        // SAFETY: a guard of this test's own memory.
        unsafe { *(guard as *mut u8) ^= 1 };
        board.region = None;
        (board, end)
    });
    assert_eq!(result.1, Err(STRAY), "{}", text(&result.0));
}

/// All registers that step 7 reads, once each.
fn read_in_step_7(board: &Orin) -> Vec<u32> {
    let reads = step_7(board).into_iter().filter_map(|event| match event {
        Read(offset) if !of_pmu(offset) => Some(offset),
        _ => None,
    });
    let mut all: Vec<_> = reads.collect();
    all.sort_unstable();
    all.dedup();
    all
}

/// Those that step 7 reads before its first write, and that it cannot do
/// without: without an answer nothing is changed.
const FIRST: [u32; 25] = [
    0x40_0700, 0x40_9800, 0x40_0100, 0x40_9818, 0x40_9b00, 0x40_9c18, 0x40_9100, 0x41_a100, 0x600,
    0x2_2430, 0x2_2434, 0x50_0c30, 0x50_0c34, 0x10_0c80, 0x10_0cc4, 0x40_4170, 0x40_0088,
    0x40_0080, 0x40_64c0, 0x41_980c, 0x41_be08, 0x41_9bd8, 0x41_9ba4, 0x41_9c04, 0x50_4728,
];
const FIRST_MORE: [u32; 9] = [
    0x50_472c,
    // Of the runlist: its table, doorbell, PBDMA, state, whether it is off, and
    // its engine; the channel, and what is on the PBDMA.
    L0 + 0x04,
    L0 + 0x08,
    L0 + 0x10,
    L0 + 0x8c,
    L0 + 0x94,
    L0 + 0x200,
    C0,
    P0 + 0x15c,
];
/// And those that it needs later: the flushes, and the runlist's address.
const LATER: [u32; 4] = [0x7_0000, 0x7_0010, L0 + 0x80, L0 + 0x84];

/// Without an answer of these for good there is no pass. Any other register may
/// be silent, whether or not it takes what is written to it.
#[test]
fn only_these_registers_must_answer() {
    let (good, _) = go(|_| {});
    let all = read_in_step_7(&good);
    let is_first = |o: &u32| of_table(*o) || FIRST.contains(o) || FIRST_MORE.contains(o);
    let is_needed =
        |o: &u32| is_first(o) || LATER.contains(o) || FENCES.contains(o) || FLAGS.contains(o);
    for needed in FIRST.iter().chain(&FIRST_MORE).chain(&LATER) {
        assert!(all.contains(needed), "{needed:#x}");
    }
    let may_be_silent = all.iter().filter(|o| !is_needed(o)).count();
    assert_eq!(may_be_silent, 49, "{all:x?}");
    let both: Vec<_> = all.iter().flat_map(|o| [(*o, false), (*o, true)]).collect();
    each_of(&both, |(offset, refuses)| {
        let result = host(move |host| {
            host.values = vec![(offset, NO)];
            if refuses {
                host.refuse = vec![offset];
            }
        });
        if !is_needed(&offset) {
            passed_with(&result, &format!("at {offset:#08x} does not answer"));
            return;
        }
        assert!(result.1.is_err(), "{offset:#x}");
        let all = text(&result.0);
        let at = all.find("Step 7 has failed").unwrap();
        let why = all[at..].lines().next().unwrap();
        let named = why.contains(&format!("at {offset:#08x}"));
        // A write that was refused is told as such, and the line before names it.
        let is_refused = refuses && why.contains("the GPU refused an access");
        let is_flush = [0x7_0000, 0x7_0010].contains(&offset);
        assert!(
            FENCES.contains(&offset) || named || is_refused && is_flush,
            "{why}"
        );
        if is_first(&offset) {
            failed(&result, LOOK);
            wrote_nothing(&result.0);
        }
    });
}

/// One that has answered, and then does not any more.
#[test]
fn a_register_that_falls_silent() {
    let (good, _) = go(|_| {});
    let written: Vec<_> = writes(&step_7(&good)).into_iter().map(|(o, _)| o).collect();
    let mut both: Vec<_> = read_in_step_7(&good);
    both.retain(|offset| written.contains(offset));
    both.retain(|offset| !FLAGS.contains(offset));
    assert_eq!(both.len(), 20, "{both:x?}");
    // Settings that were right when they were read before, and are only looked at
    // once more.
    let may_be_silent = [
        0x40_9614,
        0x41_a614,
        0x40_9b00,
        0x41_980c,
        0x41_be08,
        0x40_64c0,
        L0 + 0x300,
        L0 + 0x28,
    ];
    each_of(&both, |offset| {
        let result = host(move |host| host.mute = vec![offset]);
        if may_be_silent.contains(&offset) {
            return passed(&result);
        }
        assert!(result.1.is_err(), "{offset:#x}");
        let all = text(&result.0);
        let at = all.find("Step 7 has failed").unwrap();
        let why = all[at..].lines().next().unwrap();
        let is_fecs = offset == 0x40_9800 && why.contains("does not answer");
        assert!(is_fecs || why.contains(&format!("{offset:#08x}")), "{why}");
    });
}

/// Every read outside the lists gives an error answer once, which leaves its
/// flag, and in each list the first ones, some of the middle and the last ones.
#[test]
fn one_error_answer_ends_nothing_without_a_name() {
    let (good, _) = go(|_| {});
    let events = step_7(&good);
    let is_read = |event: &&Event| matches!(event, Read(_));
    let before =
        good.events().iter().filter(is_read).count() - events.iter().filter(is_read).count();
    let mut reads = Vec::new();
    let mut list = None;
    let mut lists = Vec::new();
    for event in &events {
        match event {
            Announced(line) if line.starts_with("write list") => list = Some(Vec::new()),
            Said(line) if line.starts_with("list ") => lists.extend(list.take()),
            Read(offset) => {
                let number = reads.len();
                if let Some(list) = &mut list {
                    list.push(number);
                }
                reads.push(*offset);
            }
            _ => {}
        }
    }
    assert_eq!(lists.len(), 5);
    let is_left_out = |number: usize| {
        lists.iter().any(|list: &Vec<usize>| {
            let place = list.iter().position(|n| *n == number);
            place.is_some_and(|place| {
                let middle = list.len() / 2;
                !(place < 14 || (middle..middle + 14).contains(&place) || place + 14 >= list.len())
            })
        })
    };
    let first_change = {
        let at = events.iter().position(|e| matches!(e, Wrote(0x40_0614, _)));
        events[..at.unwrap()].iter().filter(is_read).count()
    };
    let numbered: Vec<_> = reads.iter().copied().enumerate().collect();
    let numbered: Vec<_> = numbered
        .into_iter()
        .filter(|(i, _)| !is_left_out(*i))
        .collect();
    // What is read once and must be right: the runlist's address.
    let once = [L0 + 0x80, L0 + 0x84];
    let ended = std::sync::Mutex::new(Vec::new());
    each_of(&numbered, |(i, offset)| {
        let result = go(|board| {
            let mut chip = board.chip.borrow_mut();
            chip.bad_read = Some((before + i + 1, NO));
            chip.bad_read_is_noted = true;
        });
        let events = step_7(&result.0);
        let same = events.iter().filter(|e| matches!(e, Read(_))).nth(i);
        assert_eq!(same, Some(&Read(offset)));
        if result.1.is_ok() {
            return passed(&result);
        }
        let all = text(&result.0);
        let named = all.contains(&format!("at {offset:#08x} does not answer"));
        assert!(
            named || FENCES.contains(&offset),
            "read {i}, {offset:#x}:\n{all}"
        );
        let may_end = once.contains(&offset) || FLAGS.contains(&offset) || FENCES.contains(&offset);
        if !may_end {
            ended.lock().unwrap().push((i, i <= first_change, offset));
        }
    });
    let ended = ended.into_inner().unwrap();
    assert_eq!(ended, [], "{ended:x?}");
}

/// When this line came, the last time: step 6 says some of it, too.
fn begins(board: &Orin, wanted: &str) -> u64 {
    let chip = board.chip.borrow();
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
    found.unwrap_or_else(|| panic!("no '{wanted}'"))
}

#[test]
fn it_stops_when_told() {
    let slow = |chip: &mut Chip| {
        let host = chip.copy.as_mut().unwrap();
        host.marks = [(300_000, 0), (300_000, 0)];
        host.leaves = [100_000, 150_000];
        let engine = chip.engine.as_mut().unwrap();
        engine.bind.after = 300_000;
        engine.save.after = 300_000;
    };
    let (good, _) = with(slow);
    let begins = |wanted: &str| begins(&good, wanted);
    let cases = [
        ("GPU step 7: ", LOOK),
        ("write 0x400614", ENGINE),
        ("write 0x070000: memory flush", CHANNEL),
        ("write list 4 ", STATE),
        ("write list 28 ", STATE),
        ("submit the runlist", SUBMIT),
        ("ring the doorbell 0xbb0090. Commands C1", C1),
        ("ring the doorbell 0xbb0090. Commands C2", C2),
        ("disable the channel", STOP),
    ];
    let cases = cases.map(|(line, part)| (begins(line) + 30_000, part));
    each_of(&cases, |(time, part)| {
        let result = go(|board| {
            board.chip.borrow_mut().at_step_7 = Some(Box::new(slow));
            board.stop_at = Some((time, Reason::TooHot));
        });
        failed(&result, &format!("{part}told to stop: the chip is too hot"));
        // The marks did not get their time, so they say nothing.
        has_not(&result.0, "so the channel");
        has_not(&result.0, "so commands");
        if [C1, C2].contains(&part) {
            has(&result.0, "mark C2: 0x");
        }
    });
    // The limit of the whole step.
    let from = begins("GPU step 7: ");
    let result = go(|board| {
        board.boundary_takes = 90_000;
        board.boundary_slow_from = from;
    });
    has(&result.0, "it took longer than 10000 ms");
    assert_eq!(result.1, Err(UNKNOWN));
}

/// How old the PMU's program is when step 7 begins.
fn age() -> u64 {
    age_in(&go(|_| {}).0)
}

fn age_in(board: &Orin) -> u64 {
    let events = board.events();
    let access = |e: &&Event| matches!(e, Read(_) | Wrote(..));
    let all = events.iter().filter(access).count();
    let in_7 = step_7(board).iter().filter(access).count();
    let mut accesses = events.iter().filter(access);
    let start = accesses.position(|e| *e == Wrote(0x10_b388, 1));
    let chip = board.chip.borrow();
    chip.times[all - in_7] - chip.times[start.unwrap()]
}

/// A write of a list that is refused leaves the same flag as a PMU that does not
/// answer. It must not be cleared under that name.
#[test]
fn a_refused_write_is_not_taken_for_the_pmu() {
    let first = {
        let lists = ContextLists::parse(our_files()[0].1).unwrap();
        lists.registers.get(0).unwrap().address()
    };
    // The PMU is silent when it is looked after right before the list, whose line
    // takes 27 ms, and in the middle of a slow list, after the refused write.
    for (takes, list, after, refused, part) in [
        (1, "write list 7 ", -27_020, 0x40_4488, METHODS),
        (30, "write list 5 ", 3000, first, STATE),
    ] {
        let slow = move |chip: &mut Chip| chip.access_takes = takes;
        let (good, _) = with(slow);
        let base = begins(&good, "GPU step 7: ");
        let from = age_in(&good) + begins(&good, list) - base;
        let silent = move |chip: &mut Chip| {
            slow(chip);
            chip.pmu.as_mut().unwrap().silent_from = from.saturating_add_signed(after);
        };
        // The PMU alone is no failure of the list.
        let alone = with(silent);
        has(&alone.0, "list 7 is written after ");
        has(&alone.0, "NOTE: the PMU was closed when we asked it");
        let result = with(move |chip| {
            silent(chip);
            chip.copy.as_mut().unwrap().refuse = vec![refused];
        });
        failed(
            &result,
            &format!("{part}the GPU refused an access or had an error"),
        );
        has(&result.0, "it was writing list ");
    }
}

#[test]
fn the_pmu_is_served_in_waits_and_lists() {
    let age = age();
    // Its log is small: a line every 100 ms is seen only if it is served.
    let result = with(move |chip| {
        let engine = chip.engine.as_mut().unwrap();
        engine.bind.after = 900_000;
        engine.save.after = 900_000;
        let pmu = chip.pmu.as_mut().unwrap();
        for n in 0..50u8 {
            let line = [b"line ", &[b'A' + n][..], b"\0"].concat();
            pmu.log.push((age + 1000 + u64::from(n) * 100_000, line));
        }
    });
    passed(&result);
    let all = text(&result.0);
    for n in 0..45u8 {
        let line = format!("PMU says: line {}", char::from(b'A' + n));
        assert!(all.contains(&line), "no '{line}' in:\n{all}");
    }
    // Within the lists, too.
    let list = &all[all.find("write list 28").unwrap()..all.find("list 28 is written").unwrap()];
    assert!(list.contains("PMU says: line "), "{all}");

    let halts = with(move |chip| {
        let pmu = chip.pmu.as_mut().unwrap();
        pmu.later.push((age + 2_000_000, 0x10_b388, 0x90));
    });
    let all = text(&halts.0);
    assert!(all.contains("the PMU's program: it has halted"), "{all}");
    assert_eq!(halts.1, Err(UNKNOWN));
    // Closed for a while is nothing, for ever is a failure.
    passed(&with(move |chip| {
        let pmu = chip.pmu.as_mut().unwrap();
        pmu.closed.push((age + 2_000_000, age + 2_050_000));
    }));
    let gone = with(move |chip| {
        chip.engine.as_mut().unwrap().bind.after = 1_900_000;
        chip.pmu
            .as_mut()
            .unwrap()
            .closed
            .push((age + 1_000_000, EVER));
    });
    has(&gone.0, "the PMU was closed or gave only error answers");
    assert_eq!(gone.1, Err(UNKNOWN));
}

/// The window lets step 7 touch its own registers, the four checked lists and
/// the engine's settings, and nothing else.
#[test]
fn step_7_may_touch_only_its_own_list() {
    let covered = |offset: u32, write: bool| {
        regs::STEP_7.iter().any(|register| {
            let rows = (0..).map_while(|i| register.row(i));
            let mut rows = rows.filter(|row| !write || !matches!(row.allowed(), regs::Use::Read));
            rows.any(|row| row.offset() == offset)
        })
    };
    let lists = ContextLists::parse(our_files()[0].1).unwrap();
    let mut checked: Vec<_> = (0..561)
        .map(|n| lists.registers.get(n).unwrap().address())
        .collect();
    checked.extend(PAIRS.map(|(register, _)| register));
    let parts = floorsweeping([(0, 0); 8], 0, 0);
    checked.extend(parts.iter().map(|step| step.register()));
    checked.extend((0..4).flat_map(|n| [0x50_4608 + n * 0x800, 0x50_0c10 + n * 4]));
    for (result, name) in [
        (go(|_| {}), "good"),
        (host(|host| host.leaves = [EVER; 2]), "stuck"),
        (host(|host| host.marks[0].0 = EVER), "no mark"),
        (engine(|engine| engine.bind = NEVER), "no answer"),
    ] {
        for event in step_7(&result.0) {
            match event {
                Read(offset) => assert!(covered(offset, false), "{name}: {offset:#x}"),
                Wrote(offset, _) => assert!(
                    covered(offset, true) || checked.contains(&offset),
                    "{name}: {offset:#x}"
                ),
                _ => {}
            }
        }
    }
    // The engine's reset and channel access, interrupt enables towards the CPU,
    // clock gating, BAR1, BAR2, the copy engines.
    for never in [
        0x600,
        0x40_0500,
        0x40_013c,
        0x40_0138,
        0x40_0130,
        0x40_0100,
        L0 + 0x140,
        L0 + 0x50,
        0x4_0170,
        0x4_0190,
        0x1704,
        0x1714,
        0x10_4514,
    ] {
        assert!(!covered(never, true), "{never:#x}");
    }
}
