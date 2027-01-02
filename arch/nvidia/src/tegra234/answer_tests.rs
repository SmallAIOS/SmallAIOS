// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step 10 on the simulated board, with a small made-up model. Its "answer" is a
//! chain: each vector is made of the results of the launch before. So one wrong
//! or old result anywhere changes the end.
//!
//! The kernel's stand-in is that of step 9, and its times, clocks and rates are
//! those that our board has logged there: a launch may pass here with nothing
//! that the board has not shown.

extern crate std;

use alloc::{boxed::Box, format, rc::Rc, string::String, vec, vec::Vec};
use core::cell::RefCell;
use core::fmt;
use std::sync::OnceLock;

use super::answer::{Count, Ended, Gpu, Model, Part, Product, Said};
use super::channel_run::Gap;
use super::copy_simulator::EVER;
use super::copy_tests::each_of;
use super::first_context_tests::our_files;
use super::matrix::Case;
use super::matrix_tests::{prepare, Result9, BEFORE, DOORBELL, UNKNOWN};
use super::region::tests::{lend, unmap, window};
use super::simulator::Event::{self, Read, Said as Told, Wrote};
use super::simulator::{Chip, Orin, SECOND};
use super::steps::{go_through, run, End};
use super::vector_simulator::{Fault, Part as Stale, Program, Slip};
use smallaios_kernel::work_gate::Reason;

/// Launches of steps 8 and 9.
const EARLIER: usize = BEFORE + 41;
/// Rows and columns of its matrices, one behind the other in the copy.
const MATRICES: [(usize, usize); 3] = [(128, 1024), (256, 1024), (128, 2048)];
/// So many tokens has the answer, each with all matrices.
const TOKENS: usize = 100;
/// Of the answer, and as many of the second pass.
const LAUNCHES: usize = TOKENS * MATRICES.len();
/// Of the whole step.
const ALL: usize = MATRICES.len() + 2 * LAUNCHES;
const COMPARED: &str = "with the products of one token of the model, compared: ";
const ANSWER: &str = "with the answer of the model: ";
const CHECKED: &str = "with the second pass over the answer, compared: ";
const OUTSIDE: &str = "a product is outside its bound";
const OTHER_LOGITS: &str = "the second pass has other logits than the answer";

/// What the made-up model does wrong itself.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Mistake {
    /// A weight at a wrong place, which its own check finds.
    Misplaced,
    CannotFill,
    /// It asks for a product before a part, or for one that is not there.
    TooSoon,
    Outside,
    /// It goes on after an error, and says that all was well.
    Swallows,
    /// It says that the GPU did one launch more in this part.
    Counts(usize),
    /// It says that nothing was multiplied.
    CountsNothing,
    /// It works for 150 ms without a look after the PMU, before launch 5 of the
    /// answer.
    Slow,
    /// It says that a product had other bits, of the first part or of the second
    /// pass, or how far a logit is.
    OtherBits(usize),
    Far(f32),
    /// After each launch of the second pass the CPU works for so many times 10 ms,
    /// and asks after each.
    Compares(usize),
}

struct MadeUp {
    chip: Rc<RefCell<Chip>>,
    mistake: Option<Mistake>,
    /// Bits of the last results, for the test.
    end: Rc<RefCell<Vec<u32>>>,
}

fn weight(at: usize) -> u16 {
    // Of either sign, from 2^-10 to 2^-7.
    let bits = (at as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 40;
    (bits as u16 & 0x81ff) + (117 << 7)
}

fn place_of(matrix: usize) -> usize {
    let bytes = |(rows, cols): &(usize, usize)| rows * cols * 2;
    MATRICES[..matrix].iter().map(bytes).sum()
}

/// By row and column, where the kernel looks: panels of 32 rows, in them words of
/// four columns.
fn index(cols: usize, row: usize, col: usize) -> usize {
    row / 32 * 32 * cols + col / 4 * 128 + row % 32 * 4 + col % 4
}

/// What the kernel must give for one row.
fn result(matrix: usize, row: usize, input: &[f32]) -> f32 {
    let (_, cols) = MATRICES[matrix];
    let mut sums = [0f32; 4];
    for (col, x) in input.iter().enumerate() {
        let bits = weight(place_of(matrix) / 2 + index(cols, row, col));
        let w = f32::from_bits(u32::from(bits) << 16);
        sums[col % 4] = w.mul_add(*x, sums[col % 4]);
    }
    (sums[0] + sums[1]) + (sums[2] + sums[3])
}

/// The first vector.
fn first() -> Vec<f32> {
    (0..2048).map(|i| 1.0 + (i % 7) as f32 / 8.0).collect()
}

/// The vector of a launch, made of the last results: as large as before, whatever
/// the sums were.
fn next_input(number: usize, last: &[f32]) -> Vec<f32> {
    let (_, cols) = MATRICES[number % MATRICES.len()];
    let bits = |at: usize| last[at % last.len()].to_bits() & 0x807f_ffff | 0x3f80_0000;
    (0..cols).map(|at| f32::from_bits(bits(at))).collect()
}

/// What each launch of the answer must give, worked out without a GPU.
fn chain() -> &'static [Vec<f32>] {
    static CHAIN: OnceLock<Vec<Vec<f32>>> = OnceLock::new();
    CHAIN.get_or_init(|| {
        let mut last = first();
        let results = (0..LAUNCHES).map(|number| {
            let (matrix, input) = (number % MATRICES.len(), next_input(number, &last));
            let rows = 0..MATRICES[matrix].0;
            last = rows.map(|row| result(matrix, row, &input)).collect();
            last.clone()
        });
        results.collect()
    })
}

fn bits(numbers: &[f32]) -> Vec<u32> {
    numbers.iter().map(|x| x.to_bits()).collect()
}

/// The CPU's comparison. No made-up number is near enough but the right one.
fn compare(gpu: &mut dyn Gpu, matrix: usize, found: &[f32], wanted: &[f32]) -> Result<(), Ended> {
    for (row, (found, wanted)) in found.iter().zip(wanted).enumerate() {
        if found.to_bits() != wanted.to_bits() {
            gpu.tell(format_args!("matrix {matrix}, row {row}: {found:e}"));
            return Err(Ended::Wrong(OUTSIDE));
        }
    }
    Ok(())
}

impl MadeUp {
    fn does(&self, mistake: Mistake) -> bool {
        self.mistake == Some(mistake)
    }

    fn multiply(&self, gpu: &mut dyn Gpu, matrix: usize, x: &[f32]) -> Result<Vec<f32>, Ended> {
        let (rows, cols) = MATRICES[matrix];
        let at = place_of(matrix);
        let mut output = vec![0f32; rows];
        gpu.multiply(Product { at, rows, cols }, x, &mut output)?;
        gpu.between()?;
        Ok(output)
    }

    fn all(&self, gpu: &mut dyn Gpu) -> Result<(), Ended> {
        let first = first();
        if self.does(Mistake::TooSoon) {
            self.multiply(gpu, 0, &first[..1024])?;
        }
        gpu.begin(Part::Compared)?;
        for (matrix, (_, cols)) in MATRICES.into_iter().enumerate() {
            let results = self.multiply(gpu, matrix, &first[..cols])?;
            let wanted: Vec<f32> = (0..results.len())
                .map(|row| result(matrix, row, &first[..cols]))
                .collect();
            compare(gpu, matrix, &results, &wanted)?;
        }
        gpu.begin(Part::Answer)?;
        let mut last = first.clone();
        for number in 0..LAUNCHES {
            if number == 5 && self.does(Mistake::Slow) {
                gpu.between()?;
                self.chip.borrow_mut().time += 150_000;
            }
            let matrix = number % MATRICES.len();
            last = self.multiply(gpu, matrix, &next_input(number, &last))?;
        }
        *self.end.borrow_mut() = bits(&last);
        gpu.begin(Part::Checked)?;
        last = first;
        for (number, wanted) in chain().iter().enumerate() {
            let matrix = number % MATRICES.len();
            last = self.multiply(gpu, matrix, &next_input(number, &last))?;
            if let Some(Mistake::Compares(times)) = self.mistake {
                for _ in 0..times {
                    self.chip.borrow_mut().time += 10_000;
                    gpu.between()?;
                }
            }
            compare(gpu, matrix, &last, wanted)?;
        }
        if bits(&last) != *self.end.borrow() {
            return Err(Ended::Wrong(OTHER_LOGITS));
        }
        if self.does(Mistake::Outside) {
            let (at, rows, cols) = (place_of(3), 1 << 13, 1024);
            gpu.multiply(Product { at, rows, cols }, &[1.0; 1024], &mut [])?;
        }
        Ok(())
    }
}

impl Model for MadeUp {
    fn bytes(&self) -> usize {
        place_of(MATRICES.len())
    }

    fn fill(&self, copy: &mut [u8], go_on: &mut dyn FnMut() -> bool) -> Result<(), String> {
        assert_eq!(copy.len(), self.bytes());
        if self.does(Mistake::CannotFill) {
            return Err("no weights".into());
        }
        for (at, bytes) in copy.chunks_exact_mut(2).enumerate() {
            bytes.copy_from_slice(&weight(at).to_le_bytes());
            if at % 0x1_0000 == 0 && !go_on() {
                return Err("cancelled".into());
            }
        }
        if self.does(Mistake::Misplaced) {
            copy.swap(100_000, 100_001);
        }
        Ok(())
    }

    fn check(&self, copy: &[u8], _: &mut dyn FnMut() -> bool) -> Result<(), String> {
        let wrong = |(at, bytes): &(usize, &[u8])| **bytes != weight(*at).to_le_bytes();
        match copy.chunks_exact(2).enumerate().find(wrong) {
            Some((at, _)) => Err(format!("weight {at} is not at its place")),
            None => Ok(()),
        }
    }

    fn answer(&mut self, gpu: &mut dyn Gpu) -> Result<Said, Ended> {
        let mut counts = [MATRICES.len(), LAUNCHES, LAUNCHES].map(|launches| Count {
            products: launches,
            launches,
        });
        match self.mistake {
            Some(Mistake::Swallows) => {
                let _ = self.all(gpu);
                // Nothing brings the GPU back.
                assert_eq!(gpu.between(), Err(Ended::Gpu));
                assert_eq!(gpu.begin(Part::Answer), Err(Ended::Gpu));
                assert_eq!(self.multiply(gpu, 0, &[1.0; 1024]), Err(Ended::Gpu));
            }
            Some(Mistake::Counts(part)) => counts[part].launches += 1,
            Some(Mistake::CountsNothing) => counts = [Count::default(); 3],
            _ => {}
        }
        if !self.does(Mistake::Swallows) {
            self.all(gpu)?;
            gpu.tell(format_args!("a line of the model at the end of a part"));
        }
        let [compared, answer, checked] = counts;
        let equal =
            |part, count: Count| count.products - usize::from(self.does(Mistake::OtherBits(part)));
        Ok(Said {
            compared,
            answer,
            checked,
            equal: [equal(0, compared), equal(1, checked)],
            worst: 0.083,
            positions: 8,
            unseen: 171,
            farthest: match self.mistake {
                Some(Mistake::Far(far)) => far,
                _ => 0.000_046,
            },
            usual: 0.001,
        })
    }
}

/// The steps borrow a model for ever, and only here it is freed after them.
fn with_model<T>(model: MadeUp, work: impl FnOnce(&'static mut dyn Model) -> T) -> T {
    let model = Box::into_raw(Box::new(model));
    // SAFETY: `work` leaves no reference behind: each board gives its model back.
    let result = work(unsafe { &mut *model });
    // SAFETY: from `into_raw`, and nobody has it any more.
    drop(unsafe { Box::from_raw(model) });
    result
}

/// Steps 1 to 10, and what the last launch gave.
fn go(mistake: Option<Mistake>, change: impl FnOnce(&mut Orin)) -> (Result9, Vec<u32>) {
    let end = Rc::new(RefCell::new(Vec::new()));
    let result = lend(|region| {
        let mut board = Orin::with_context(region, our_files());
        prepare(&mut board);
        board.most_rows = 128;
        // More than the model needs, and no whole number of MiB or tiles.
        board.window = Some(window(0x30_3000));
        let chip = board.chip.clone();
        let end = end.clone();
        with_model(MadeUp { chip, mistake, end }, |model| {
            board.model = Some(model);
            change(&mut board);
            let end = go_through(&mut board, 10).map(|running| running.is_some());
            give_back(&mut board);
            board.model = None;
            (board, end)
        })
    });
    let end = end.take();
    (result, end)
}

fn give_back(board: &mut Orin) {
    board.region = None;
    if let Some((start, end)) = board.window.take().map(|window| window.span()) {
        unmap(start, end - start);
    }
}

fn change_kernels(
    board: &mut Orin,
    change: impl FnOnce(&mut super::vector_simulator::Kernels) + 'static,
) {
    let change = |chip: &mut Chip| change(&mut chip.copy.as_mut().unwrap().kernels);
    board.chip.borrow_mut().at_step_7 = Some(Box::new(change));
}

/// Launch `number` of step 10, counted from 0, goes wrong.
fn fault(number: usize, fault: Fault) -> Result9 {
    let faults = vec![(EARLIER + number, fault)];
    go(None, |board| {
        change_kernels(board, |kernels| kernels.faults = faults)
    })
    .0
}

fn text(board: &Orin) -> String {
    let all = board.text();
    let start = all.find("GPU step 10: ");
    all[start.unwrap_or_else(|| panic!("no step 10:\n{all}"))..].into()
}

#[track_caller]
fn has(board: &Orin, wanted: impl fmt::Display) {
    let (all, wanted) = (text(board), format!("{wanted}"));
    assert!(all.contains(&wanted), "no '{wanted}' in:\n{all}");
}

fn step_10(board: &Orin) -> Vec<Event> {
    let mut events = board.events();
    let first = |e: &Event| matches!(e, Told(line) if line.starts_with("GPU step 10: "));
    let start = events.iter().position(first).expect("no step 10");
    events.split_off(start)
}

fn bells(board: &Orin) -> usize {
    step_10(board).iter().filter(|e| **e == DOORBELL).count()
}

/// Temperature and PMU get their turns at least every 100 ms.
#[track_caller]
fn no_long_gap(board: &Orin) {
    let is_access = |event: &&Event| matches!(event, Read(_) | Wrote(..));
    let begins = {
        let chip = board.chip.borrow();
        let after = step_10(board).iter().filter(is_access).count();
        chip.times[chip.times.len() - after]
    };
    let looks = board.boundaries.windows(2).filter(|pair| pair[1] >= begins);
    let longest = looks.map(|pair| pair[1] - pair[0]).max().unwrap();
    assert!(longest < SECOND / 10, "{longest} us:\n{}", text(board));
}

#[track_caller]
fn passed((board, end): &Result9) {
    assert_eq!(*end, Ok(true), "{}", text(board));
    let all = board.text();
    assert!(
        !all.contains("FAILED") && !all.contains("has failed"),
        "{all}"
    );
    has(board, "THE MODEL HAS ANSWERED WITH ALL ITS MATRIX PRODUCTS ON THE GPU: 300 products in 300 launches for the answer, 3 in 3 for the token compared before, and 300 in 300 for the second pass. Error words not seen: 0");
    has(
        board,
        "THE CPU HAS COMPARED EVERY PRODUCT OF THE SECOND PASS: 300 of 300, all within the bound, ",
    );
    has(board, "The answer's own products were not compared. Its logits have the same bits as the second pass's at all 8 positions. That speaks against any fault that changes a logit. A very small one can be rounded away before, and 171 products reach no logit at all. ");
    has(board, "ON THE CPU: embedding, norms, rotary positions, attention, activation, cache and the choice of each token. ");
    has(board, "GPU step 10 of 10 done");
    let chip = board.chip.borrow();
    assert_eq!(chip.flags, [0; 3]);
    let host = chip.copy.as_ref().unwrap();
    assert_eq!(host.doorbells, 2 + EARLIER + ALL);
    assert_eq!(host.submits[..], [2, 0]);
}

/// Failed for this reason and for good: a report, no launch after it, and the
/// board goes off.
#[track_caller]
fn failed((board, end): &Result9, why: &str) {
    let all = text(board);
    let wanted = format!("Step 10 has failed {why}");
    has(board, &wanted);
    assert_eq!(all.matches("Step 10 has failed").count(), 1, "{all}");
    has(
        board,
        format!(
            "GPU step 10 of 10 FAILED: {}",
            &why[why.find(": ").unwrap() + 2..]
        ),
    );
    assert!(!all.contains("THE MODEL HAS ANSWERED"), "{all}");
    assert_eq!(*end, Err(UNKNOWN), "{all}");
    has(board, "flags left by step 10: ring");
    has(board, " us between two looks after the PMU");
    let last = all.lines().last().unwrap();
    assert!(last.ends_with("STILL ON appears: CUT THE POWER AT ONCE"));
    let events = step_10(board);
    let is_failure = |e: &Event| matches!(e, Told(line) if line.starts_with("Step 10 has failed"));
    let at = events.iter().position(is_failure).unwrap();
    assert!(
        !events[at..].contains(&DOORBELL),
        "a launch after a failure"
    );
    no_long_gap(board);
}

#[test]
fn a_model_answers_with_the_gpu() {
    let (result, end) = go(None, |_| {});
    passed(&result);
    no_long_gap(&result.0);
    let board = &result.0;

    // The same chain without a GPU.
    assert_eq!(end, bits(chain().last().unwrap()));

    // Every launch reads its matrix from the window and nothing else, and each
    // vector and result has the place after the last one's.
    let chip = board.chip.borrow();
    let launches = &chip.copy.as_ref().unwrap().kernels.launches[EARLIER..];
    assert_eq!(launches.len(), ALL);
    for (number, (program, places, rows)) in launches.iter().enumerate() {
        let matrix = number % 3;
        assert_eq!(
            (*program, *rows as usize),
            (Program::Product, MATRICES[matrix].0)
        );
        let wanted = [
            0x4000_0000 + place_of(matrix) as u64,
            0x100e_8000 + 0x2000 * (number as u64 % 4),
            0x1010_1000 + 0xa000 * ((41 + number) as u64 % 2),
        ];
        assert_eq!(places[..], wanted, "{number}");
    }
    drop(chip);

    let all = board.text();
    for line in [
        "1310720 bytes of the model's weights in high memory, from 0x",
        ": written in the kernel's order, and each found at its place, in ",
        "the window with weights in high memory, read-only. Nobody could look",
        "THE MATRIX PRODUCT IS RIGHT: 41 of 41, bits equal in 41 of 41. ",
        "GPU step 9 of 10 done. Its channel stays for step 10 and is taken off after it\nGPU step 10: ",
    ] {
        assert!(all.contains(line), "no '{line}' in:\n{all}");
    }
    let get = (2 + EARLIER + ALL) % 512;
    for line in [
        "ring the doorbell for all products of one token of the model. The CPU compares each",
        "ring the doorbell for the answer: every product with a weight matrix",
        "one token, compared: ",
        " ms of them in 3 launches, ",
        " ms of them in 300 launches, ",
        " us between two looks after the PMU\n",
        " us of them while the CPU worked for itself: between looks ",
        "ring the doorbell for a second pass over the prompt and the answer. The CPU compares each",
        "300 of 300, all within the bound, 300 with the CPU's bits. The largest error is 0.0830 of",
        "before, 3 of 3 have the CPU's bits\n",
        "reach no logit at all. No logit is further than 0.000046 from the CPU's",
        &format!("it has read {get} entries of its ring\nthe weights in high memory are as"),
    ] {
        has(board, line);
    }
    assert!(!text(board).contains("NOTE"), "{all}");
    // A line takes 27 ms here. Nobody may write two without a look between them.
    let all = text(board);
    let line = all.lines().find(|line| line.contains("for itself: "));
    let line = line.unwrap();
    let longest = line.split(' ').nth(2).unwrap().parse::<u64>().unwrap();
    assert!((27_000..54_000).contains(&longest), "{line}");
    // What is known of the answer is on serial before the second pass begins.
    let all = text(board);
    let place = |line| all.find(line).unwrap();
    assert!(place("\nthe answer: ") < place("ring the doorbell for a second pass"));
    assert!(place("ring the doorbell for a second pass") < place("the second pass, compared: "));
    // The copy is there and checked before anything of the GPU was touched.
    let events = board.events();
    let is_line = |e: &Event| matches!(e, Told(line) if line.contains("of the model's weights"));
    let at = events.iter().position(is_line).unwrap();
    let touched = |e: &Event| matches!(e, Read(_) | Wrote(..) | Event::Mapped);
    assert!(!events[..at].iter().any(touched));
}

/// Stage S0: each part of step 10 has its split, the parts of a launch add up, and
/// each shape is counted.
#[cfg(feature = "launch-times")]
#[test]
fn each_part_of_a_launch_is_measured() {
    // Here each flush is busy at its first look, and done at the next one.
    let (result, _) = go(None, |_| {});
    passed(&result);
    let board = &result.0;
    let all = text(board);
    for (name, launches) in [
        ("one token, compared", 3),
        ("the answer", 300),
        ("the second pass, compared", 300),
    ] {
        let of = launches / 3;
        let start = format!("\n{name}, us beside each launch: prepare ");
        assert_eq!(all.matches(&start).count(), 1, "{all}");
        has(
            board,
            format_args!(
                "\n{name}: flushes not done at the first look: {launches}, {launches} and {launches} of {launches} each. "
            ),
        );
        has(
            board,
            format_args!("\n{name}, from doorbell to mark in the mean: 128x1024 {of} times "),
        );
        for shape in ["256x1024", "128x2048"] {
            has(board, format_args!(", {shape} {of} times "));
        }
    }
    // The whole beside a launch is the one that is told without the split, too.
    for line in all
        .lines()
        .filter(|line| line.contains(" us beside each launch: "))
    {
        let (_, ends) = line.rsplit_once(". Together ").unwrap();
        let (parts, whole) = ends.split_once(" of ").unwrap();
        let [parts, whole] = [parts, whole].map(|us| us.parse::<f64>().unwrap());
        assert!((parts - whole).abs() <= whole * 0.05, "{line}");
    }
    assert!(!all.contains("DO NOT ADD UP"), "{all}");
}

/// In an image that does not measure nothing of it is told.
#[cfg(not(feature = "launch-times"))]
#[test]
fn nothing_of_a_launch_is_split_without_the_feature() {
    let (result, _) = go(None, |_| {});
    passed(&result);
    let all = text(&result.0);
    for line in [
        "beside each launch: ",
        "at the first look",
        "to mark in the mean",
    ] {
        assert!(!all.contains(line), "{all}");
    }
}

/// A stage that raises the memory's rate gets the launches of a token as its
/// load, between case 1 and step 10, each with its own vector and compared.
#[cfg(feature = "orin-rates")]
#[test]
fn a_stage_gets_its_load_before_the_answer() {
    use super::matrix_run::{shape_in_round, task_of_minute};
    use super::simulator::LOAD;
    const WANTED: usize = 200;
    LOAD.set((WANTED, 0));
    let (result, _) = go(None, |_| {});
    assert_eq!(LOAD.take(), (WANTED, WANTED));
    let (board, end) = &result;
    assert_eq!(*end, Ok(true), "{}", board.text());
    let all = board.text();
    for line in [
        "200 launches of the minute, whole tokens: 1\n",
        "THE MATRIX PRODUCT IS RIGHT: 241 of 241, bits equal in 241 of 241. ",
        "THE MODEL HAS ANSWERED WITH ALL ITS MATRIX PRODUCTS ON THE GPU: 300 products in 300",
    ] {
        assert!(all.contains(line), "no '{line}' in:\n{all}");
    }
    no_long_gap(board);
    let chip = board.chip.borrow();
    let launches = &chip.copy.as_ref().unwrap().kernels.launches[EARLIER..];
    assert_eq!(launches.len(), WANTED + ALL);
    for (number, (program, places, rows)) in launches[..WANTED].iter().enumerate() {
        let shape = super::matrix::SHAPES[shape_in_round(number % 184)];
        assert_eq!((*program, *rows), (Program::Product, shape.rows.min(128)));
        let copy = task_of_minute(number).copy.unwrap() as u64;
        assert_eq!(places[1], 0x100e_8000 + 0x2000 * copy, "{number}");
    }
}

/// The launch that fails is the last one, whatever the stage asks for after it,
/// and step 10 does not begin. The failure is the launch's own.
#[cfg(feature = "orin-rates")]
#[test]
fn a_launch_that_fails_in_a_stages_load_is_the_last_one() {
    use super::simulator::LOAD;
    LOAD.set((50, 0));
    let faults = vec![(EARLIER + 10, Fault::Nothing)];
    let (result, _) = go(None, |board| {
        change_kernels(board, |kernels| kernels.faults = faults)
    });
    assert_eq!(LOAD.take(), (50, 10));
    let (board, end) = &result;
    assert!(matches!(end, Err(End::SwitchOff(_))), "{end:?}");
    let all = board.text();
    assert!(all.contains("GPU step 9 of 10 FAILED: "), "{all}");
    assert!(!all.contains("GPU step 10: "), "{all}");
    let chip = board.chip.borrow();
    assert_eq!(chip.copy.as_ref().unwrap().doorbells, 2 + EARLIER + 11);
}

/// Up to the first doorbell of step 10 nothing of the chip notices the limit. The
/// weights are in the tables, so only what is written there may differ.
#[test]
fn the_steps_before_do_the_same_with_a_limit_of_10() {
    let deeds = |limit| {
        lend(|region| {
            let mut board = Orin::with_context(region, our_files());
            prepare(&mut board);
            board.most_rows = 128;
            board.window = Some(window(0x30_0000));
            let (chip, end) = (board.chip.clone(), Rc::default());
            let mistake = None;
            with_model(MadeUp { chip, mistake, end }, |model| {
                board.model = Some(model);
                assert!(go_through(&mut board, limit).is_ok());
                board.model = None;
            });
            give_back(&mut board);
            let events = board.events();
            let bells = events.iter().enumerate().filter(|(_, e)| **e == DOORBELL);
            let (end, _) = bells.clone().nth(1 + EARLIER).unwrap();
            // Which registers of the PMU are looked at depends on the time.
            let events = events[..end].iter().filter_map(|event| match event {
                Read(offset) | Wrote(offset, _) if super::copy_tests::of_pmu(*offset) => None,
                Read(offset) => Some((0, *offset)),
                Wrote(offset, _) => Some((1, *offset)),
                _ => None,
            });
            events.collect::<Vec<_>>()
        })
    };
    let (nine, ten) = (deeds(9), deeds(10));
    let differs = nine.iter().zip(&ten).position(|(a, b)| a != b);
    assert_eq!((nine.len(), differs), (ten.len(), None));
}

/// A failure anywhere in the answer ends it: with the launch, its shape and its
/// place, one try to stop the channel, and no launch after it.
#[test]
fn a_launch_that_fails_ends_the_answer() {
    // The second matrix, 256 rows, in the middle of a token; far enough for each
    // memory to be used again.
    let number = 3 + 3 * 91 + 1;
    let launch = EARLIER + number + 1;
    let far = [
        (Fault::NeverEnds, "its mark did not come in 1000 ms. "),
        (Fault::Mark(EVER, 0), "its mark did not come in 1000 ms. "),
        (Fault::Nothing, "its mark is there, and no result. "),
        (
            Fault::Other(Slip::Block(1)),
            "its mark is there, but 128 of 256 rows have no result, first row 128",
        ),
        (
            Fault::Late(3000),
            "the kernel ended after its report: at the first look number 0 was not there",
        ),
        (
            Fault::LateNumber(77, 3000),
            "the kernel ended after its report: at the first look number 77 was not there",
        ),
        (
            Fault::Bits(200, 0x7f80_0000),
            "the result of row 200 is infinite or no number: 0x7f800000",
        ),
        (
            // Behind its 256 results.
            Fault::Stray(0x1010_1400, 1),
            "the memory beside the products changed, first at byte ",
        ),
        (
            Fault::Error(0x50_4fb0, 0x17, false),
            "its mark did not come",
        ),
        (Fault::Stale(Stale::Commands), "its mark is 0x"),
    ];
    each_of(&far, |(wrong, why)| {
        let result = fault(number, wrong);
        let all = text(&result.0);
        let start = format!("Step 10 has failed {ANSWER}launch {launch}: ");
        let line = all.lines().find(|line| line.starts_with(&start));
        let line = line.unwrap_or_else(|| panic!("no '{start}' in:\n{all}"));
        assert!(line.contains(why), "{line}");
        failed(&result, &line["Step 10 has failed ".len()..]);
        assert_eq!(bells(&result.0), number + 1);
        has(
            &result.0,
            format!("the last launch is number {launch} of {launch}. Its mark: "),
        );
        // By hand: 519 launches before this one, 2 * 248 of them gone; 2 + 519 - 512.
        has(
            &result.0,
            "for the model: 3 launches of one token, compared, 274 of the answer and 0 of the \
             second pass have ended well. The last one: 256x1024, weights from byte 0x40000 of \
             the copy on, its vector at place 2 of 4. Its memory is place 23, and its entry of \
             the ring 9",
        );
        has(
            &result.0,
            "nobody has worked them out on the CPU here. Before the launch each was no number, \
             0x7fa00000 to 0x7fbfffff",
        );
        // Also then somebody looks at all of the weights, unless the first changed
        // memory has ended the look.
        let looked = text(&result.0).contains("the weights in high memory are as they were");
        assert_eq!(looked, !matches!(wrong, Fault::Stray(..)));
    });
}

/// What only the model can see, it says.
#[test]
fn a_wrong_product_of_the_compared_token() {
    for wrong in [Fault::Other(Slip::Row(7)), Fault::Number(7, 1 << 31)] {
        let result = fault(1, wrong);
        failed(
            &result,
            &format!("{COMPARED}the model: a product is outside its bound"),
        );
        has(&result.0, "matrix 1, row ");
        assert_eq!(bells(&result.0), 2);
    }
}

/// In the answer nobody compares. But a wrong bit goes on to the end, and there the
/// second pass has another one.
#[test]
fn a_wrong_number_in_the_answer_alone_is_found_by_the_second_pass() {
    // The first launch has no old vector yet at its place, only numbers that are none.
    for (number, wrong) in [0, 200, LAUNCHES - 1]
        .map(|number| (number, Fault::Number(5, 1)))
        .into_iter()
        .chain([200, LAUNCHES - 1].map(|number| (number, Fault::Stale(Stale::Input))))
    {
        let result = fault(3 + number, wrong);
        failed(&result, &format!("{CHECKED}the model: {OTHER_LOGITS}"));
        // All its products were compared, and all were right.
        assert_eq!(bells(&result.0), ALL);
        // What is known of the answer stays on serial.
        has(&result.0, "\nthe answer: ");
        has(
            &result.0,
            "for the model: 3 launches of one token, compared, 300 of the answer and 300 of \
             the second pass have ended well",
        );
    }
}

/// One wrong product of the second pass ends it right there, after a good answer.
#[test]
fn a_wrong_product_of_the_second_pass_alone() {
    for number in [0, 200, LAUNCHES - 1] {
        for wrong in [Fault::Number(5, 1), Fault::Stale(Stale::Input)] {
            let result = fault(3 + LAUNCHES + number, wrong);
            failed(&result, &format!("{CHECKED}the model: {OUTSIDE}"));
            has(&result.0, format!("matrix {}, row ", number % 3));
            has(&result.0, "\nthe answer: ");
            assert_eq!(bells(&result.0), 3 + LAUNCHES + number + 1);
        }
    }
}

/// And so does everything that ends the answer.
#[test]
fn a_launch_that_fails_ends_the_second_pass() {
    let number = 3 + LAUNCHES + 200;
    let launch = EARLIER + number + 1;
    for (wrong, why) in [
        (Fault::NeverEnds, "its mark did not come in 1000 ms. "),
        (Fault::Nothing, "its mark is there, and no result. "),
        (
            Fault::Late(3000),
            "the kernel ended after its report: at the first look number 0 was not there",
        ),
        (
            Fault::Error(0x50_4fb0, 0x17, false),
            "its mark did not come",
        ),
    ] {
        let result = fault(number, wrong);
        let all = text(&result.0);
        let start = format!("Step 10 has failed {CHECKED}launch {launch}: ");
        let line = all.lines().find(|line| line.starts_with(&start));
        let line = line.unwrap_or_else(|| panic!("no '{start}' in:\n{all}"));
        assert!(line.contains(why), "{line}");
        failed(&result, &line["Step 10 has failed ".len()..]);
        assert_eq!(bells(&result.0), number + 1);
        has(&result.0, "\nthe answer: ");
    }
}

/// The limit of the second pass leaves room for a CPU as slow as in case 3 of step 9
/// on the board: 5192 ms for 354 million multiplications, so 173 s for the 11.8
/// thousand million of an answer. Here that is 580 ms after each launch. The PMU gets
/// its turn meanwhile.
#[test]
fn the_second_pass_has_time_for_a_slow_cpu() {
    let (result, _) = go(Some(Mistake::Compares(58)), |_| {});
    passed(&result);
    no_long_gap(&result.0);
    let all = text(&result.0);
    let line = all
        .lines()
        .find(|line| line.starts_with("the second pass, "));
    let line = line.unwrap();
    let took = line.split(' ').nth(4).unwrap().parse::<u64>().unwrap();
    assert!((174_000..200_000).contains(&took), "{line}");
    // The answer's own limit is another one, and this one ends as well.
    let (result, _) = go(Some(Mistake::Compares(85)), |_| {});
    failed(&result, &format!("{CHECKED}it took longer than 240000 ms"));
}

/// Memory that no launch writes is looked at after the last one.
#[test]
fn a_change_of_memory_is_found_at_the_end() {
    let last = ALL - 1;
    for (place, why) in [
        (0x100e_0004, "the vectors changed, first at byte 0x4"),
        // Of the last launch but one.
        (0x100e_a004, "the vectors changed, first at byte 0xa004"),
        (0x1020_0000, "the weights changed, first at byte 0x0"),
    ] {
        let result = fault(last, Fault::Stray(place, 1));
        failed(
            &result,
            &format!("{CHECKED}launch {}: {why}", EARLIER + last + 1),
        );
    }
    // The mark of an older launch, whose wait has ended long ago.
    let older = EARLIER + ALL - 40;
    let mark = 0x42_0080 + older as u64 % 248 * 64;
    let result = fault(last, Fault::Stray(mark, 2));
    let number = 0x5a08_0001 + older;
    let why = format!(
        "{CHECKED}launch {}: its mark is {:#x}, wanted {number:#x}",
        older + 1,
        number ^ 2
    );
    failed(&result, &why);
    // Weights of the model, the zeros behind them, and the guards of the window.
    for (at, why) in [
        (0x1_0000 + 77, "changed, first at byte 0x0"),
        (0x1_0000 + 0x30_2fff, "changed, first at byte 0x300000"),
        (0x1_0000 + 0x30_3000, "guard band has changed"),
    ] {
        let (result, _) = go(None, |board| {
            let (start, _) = board.window.as_ref().unwrap().span();
            let stray = Fault::StrayInMemory(start + at, 4);
            change_kernels(board, move |kernels| {
                kernels.faults = vec![(EARLIER + last, stray)];
            });
        });
        let all = text(&result.0);
        assert!(result.1.is_err() && all.contains(why), "{all}");
        assert!(!all.contains("THE MODEL HAS ANSWERED"), "{all}");
    }
}

/// Whatever a model says, the first failure of the GPU counts, and what it counts
/// must be what the GPU has done.
#[test]
fn a_model_cannot_hide_a_failure() {
    let (result, _) = go(Some(Mistake::Swallows), |board| {
        change_kernels(board, |kernels| {
            kernels.faults = vec![(EARLIER + 10, Fault::Nothing)];
        });
    });
    let why = format!(
        "{ANSWER}launch {}: its mark is there, and no result. The kernel ran, or not, and wrote \
         nothing",
        EARLIER + 11
    );
    failed(&result, &why);
    assert_eq!(bells(&result.0), 11);
    let count = "the model: it counts other launches than the GPU has done";
    for (mistake, part, why, launches) in [
        (Mistake::Counts(0), CHECKED, count, ALL),
        (Mistake::Counts(1), CHECKED, count, ALL),
        (Mistake::Counts(2), CHECKED, count, ALL),
        (Mistake::CountsNothing, CHECKED, count, ALL),
        (
            Mistake::TooSoon,
            COMPARED,
            "the model: it asks for a product outside of all parts",
            0,
        ),
        (
            Mistake::Outside,
            CHECKED,
            "launch 846: it cannot be made: no such part of the model's weights",
            ALL,
        ),
    ] {
        let (result, _) = go(Some(mistake), |_| {});
        failed(&result, &format!("{part}{why}"));
        assert_eq!(bells(&result.0), launches, "{mistake:?}");
    }
}

#[test]
fn a_long_time_without_the_pmu_is_told() {
    let (result, _) = go(Some(Mistake::Slow), |_| {});
    passed(&result);
    has(&result.0, "at most 15");
    has(
        &result.0,
        "looks after the PMU. NOTE: it wants one every 100 ms",
    );
    // After the fifth launch of the answer: the look at its end is none after it, and
    // the model asks too soon after that for another one.
    let all = text(&result.0);
    let line = all.lines().find(|line| line.contains("for itself: "));
    let line = line.unwrap();
    assert!(line.contains("at most 15"), "{line}");
    let after = format!(
        "between looks 0 and 1 after launch {}, in the answer",
        EARLIER + 3 + 5
    );
    assert!(line.ends_with(&after), "{line}");
}

/// Only what lies outside of a launch says something about the CPU's work.
#[test]
fn a_gap_in_a_launch_is_not_the_cpus() {
    let mut gap = Gap::from(100);
    gap.looked(30, 130);
    assert_eq!((gap.longest, gap.outside), (30, (30, 0, 1)));
    gap.launch_begins(7);
    gap.looked(500, 630);
    assert_eq!((gap.longest, gap.outside), (500, (30, 0, 1)));
    gap.is_ours = false;
    gap.looked(20, 650);
    gap.looked(40, 690);
    gap.looked(40, 730);
    assert_eq!((gap.longest, gap.outside), (500, (40, 7, 2)));
}

/// What may be a wrong product in the answer fails nothing, as no board has given
/// a value for it. But the end does not hide it.
#[test]
fn what_wants_an_explanation_stands_at_the_end() {
    let bits = "NOTE: PRODUCTS WITH OTHER BITS. Somebody has to explain it before the next boot";
    let far = "NOTE: A LOGIT FURTHER THAN 0.001000. PRODUCTS MAY BE WRONG IN BOTH PASSES";
    for (mistake, line, notes) in [
        (Mistake::OtherBits(0), "2 of 3 have", [true, false]),
        (
            Mistake::OtherBits(1),
            " 299 with the CPU's bits",
            [true, false],
        ),
        (Mistake::Far(0.001), "than 0.001000 from", [false, false]),
        (Mistake::Far(0.0028), "than 0.002800 from", [false, true]),
        (Mistake::Far(f32::INFINITY), "than inf from", [false, true]),
        (Mistake::Far(f32::NAN), "than NaN from", [false, true]),
    ] {
        let (result, _) = go(Some(mistake), |_| {});
        passed(&result);
        has(&result.0, line);
        let all = text(&result.0);
        let end = &all[all.find("THE MODEL HAS ANSWERED").unwrap()..];
        assert_eq!([bits, far].map(|note| end.contains(note)), notes, "{end}");
    }
}

/// The work gate is asked before every doorbell, and the time has an end.
#[test]
fn the_answer_ends_when_the_board_says_so() {
    let (good, _) = go(None, |_| {});
    // In the answer, and in the second pass.
    for (begun, part, limit) in [
        (3 + LAUNCHES - 99, ANSWER, 60_000),
        (ALL - 99, CHECKED, 240_000),
    ] {
        let time = {
            let chip = good.0.chip.borrow();
            let is_access = |event: &&Event| matches!(event, Read(_) | Wrote(..));
            let accesses = chip.events.iter().filter(is_access);
            let bells = accesses.zip(&chip.times).filter(|(e, _)| **e == DOORBELL);
            let times: Vec<u64> = bells.map(|(_, time)| *time).collect();
            times[times.len() - ALL + begun - 1]
        };
        let (result, _) = go(None, |board| board.refuse_at = Some((time, Reason::TooHot)));
        failed(
            &result,
            &format!("{part}no new work is accepted: the chip is too hot"),
        );
        assert_eq!(bells(&result.0), begun);
        has(&result.0, "its doorbell was not rung, ");
        let (result, _) = go(None, |board| {
            board.stop_at = Some((time, Reason::FanStopped))
        });
        failed(&result, &format!("{part}told to stop: the fan"));
        let (result, _) = go(None, |board| {
            board.boundary_takes = 400_000;
            board.boundary_slow_from = time;
        });
        // Here the board itself is slow, so nobody looks after the PMU in time.
        assert_eq!(result.1, Err(UNKNOWN));
        has(
            &result.0,
            format!("Step 10 has failed {part}it took longer than {limit} ms"),
        );
    }
}

/// Without all that it needs, step 9 is the last one, as with a limit of 9.
#[test]
fn without_a_model_step_9_is_the_last() {
    let last = |why: &str, change: fn(&mut Orin)| {
        lend(|region| {
            let mut board = Orin::with_context(region, our_files());
            prepare(&mut board);
            board.most_rows = 128;
            board.window = Some(window(0x30_0000));
            let (chip, end) = (board.chip.clone(), Rc::default());
            let mistake = None;
            let end = with_model(MadeUp { chip, mistake, end }, |model| {
                board.model = Some(model);
                change(&mut board);
                let end = run(&mut board, 10);
                board.model = None;
                end
            });
            give_back(&mut board);
            let all = board.text();
            assert_eq!(end, End::CutThePower, "{all}");
            let note = format!("NOTE: step 10 {why}. Nothing beyond step 9 is done");
            assert!(all.contains(&note), "{all}");
            assert!(all.contains("GPU step 9 of 9 done"), "{all}");
            assert!(!all.contains("GPU step 10"));
        });
    };
    last(
        "needs a model that has answered on the CPU, and there is none",
        |board| board.model = None,
    );
    last(
        "needs high memory for the weights, and there is none",
        give_back_window,
    );
    last(
        "needs more high memory for the weights than there is",
        |board| {
            give_back_window(board);
            board.window = Some(window(0x13_f000));
        },
    );
    last("goes only with case 1 of step 9", |board| {
        board.case = Case::Minute;
        board.matrix_seconds = 1;
    });
}

fn give_back_window(board: &mut Orin) {
    let region = board.region.take();
    give_back(board);
    board.region = region;
}

/// What goes wrong with the copy before step 1 leaves the GPU alone.
#[test]
fn a_copy_that_is_not_right_starts_nothing() {
    let nothing = |mistake, why: &str, change: fn(&mut Orin)| {
        let ((board, end), _) = go(mistake, change);
        let all = board.text();
        assert_eq!(end, Err(End::RunOn), "{all}");
        assert!(all.contains(why) && !all.contains("GPU step 1"), "{all}");
        let touched = |e: &Event| matches!(e, Read(_) | Wrote(..) | Event::Mapped);
        assert!(!board.events().iter().any(touched));
    };
    let wrong = "No GPU step is done: the model: the copy of the weights is not right";
    nothing(
        Some(Mistake::Misplaced),
        "the weights in high memory: weight 50000 is not at its place\n",
        |_| {},
    );
    nothing(Some(Mistake::Misplaced), wrong, |_| {});
    nothing(
        Some(Mistake::CannotFill),
        "the weights in high memory: no weights\n",
        |_| {},
    );
    // A byte of the weights, and one of the zeros behind them, that memory does
    // not keep.
    for change in [
        (|board: &mut Orin| stray(board, 1000)) as fn(&mut Orin),
        |board| stray(board, 0x20_0000),
    ] {
        nothing(None, wrong, change);
    }
    nothing(
        None,
        "No GPU step is done: told to stop: the chip is too hot",
        |board| board.stop_at = Some((0, Reason::TooHot)),
    );
}

fn stray(board: &mut Orin, at: u64) {
    let (start, _) = board.window.as_ref().unwrap().span();
    board.chip.borrow_mut().strayed.push(start + 0x1_0000 + at);
}
