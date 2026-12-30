// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Step 10 on the simulated board, with a small made-up model. Its "answer" is a
//! chain: each vector is made of the results of the launch before. So one wrong
//! or old result anywhere changes the end.
//!
//! The kernel's stand-in is that of step 9, and its times, clocks and rates are
//! those that our board has logged there: a launch may pass here with nothing
//! that the board has not shown.

use alloc::{boxed::Box, format, rc::Rc, string::String, vec, vec::Vec};
use core::cell::RefCell;
use core::fmt;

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
const LAUNCHES: usize = TOKENS * MATRICES.len();
const COMPARED: &str = "with the products of one token of the model, compared: ";
const ANSWER: &str = "with the answer of the model: ";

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
    /// It says that the GPU did one launch more.
    Counts,
    /// It says that nothing was multiplied.
    CountsNothing,
    /// It works for 150 ms without a look after the PMU, before launch 5 of the
    /// answer.
    Slow,
    /// It says that a product had other bits, or how far a logit is.
    OtherBits,
    Far(f32),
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
        let first: Vec<f32> = (0..2048).map(|i| 1.0 + (i % 7) as f32 / 8.0).collect();
        if self.does(Mistake::TooSoon) {
            self.multiply(gpu, 0, &first[..1024])?;
        }
        gpu.begin(Part::Compared)?;
        for (matrix, (_, cols)) in MATRICES.into_iter().enumerate() {
            let results = self.multiply(gpu, matrix, &first[..cols])?;
            for (row, found) in results.into_iter().enumerate() {
                if found.to_bits() != result(matrix, row, &first[..cols]).to_bits() {
                    gpu.tell(format_args!("matrix {matrix}, row {row}: {found:e}"));
                    return Err(Ended::Wrong("a product is outside its bound"));
                }
            }
        }
        gpu.begin(Part::Answer)?;
        let mut last = first;
        for number in 0..LAUNCHES {
            if number == 5 && self.does(Mistake::Slow) {
                gpu.between()?;
                self.chip.borrow_mut().time += 150_000;
            }
            let matrix = number % MATRICES.len();
            let (_, cols) = MATRICES[matrix];
            // As large as before, whatever the sums were.
            let next = |at: usize| last[at % last.len()];
            let input: Vec<f32> = (0..cols)
                .map(|at| f32::from_bits(next(at).to_bits() & 0x807f_ffff | 0x3f80_0000))
                .collect();
            last = self.multiply(gpu, matrix, &input)?;
        }
        *self.end.borrow_mut() = last.iter().map(|x| x.to_bits()).collect();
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
        let mut counts = [MATRICES.len(), LAUNCHES].map(|launches| Count {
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
            Some(Mistake::Counts) => counts[1].launches += 1,
            Some(Mistake::CountsNothing) => counts = [Count::default(); 2],
            _ => {}
        }
        if !self.does(Mistake::Swallows) {
            self.all(gpu)?;
        }
        let [compared, answer] = counts;
        Ok(Said {
            compared,
            answer,
            equal: compared.products - usize::from(self.does(Mistake::OtherBits)),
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
    has(board, "THE MODEL HAS ANSWERED WITH ALL ITS MATRIX PRODUCTS ON THE GPU: 300 products in 300 launches for the answer, and 3 in 3 for the token compared before. Error words not seen: 0");
    has(
        board,
        "NOBODY HAS COMPARED THE ANSWER'S PRODUCTS ONE BY ONE. Of the token compared before, ",
    );
    has(board, "ON THE CPU: embedding, norms, rotary positions, attention, activation, cache and the choice of each token. ");
    has(board, "GPU step 10 of 10 done");
    let chip = board.chip.borrow();
    assert_eq!(chip.flags, [0; 3]);
    let host = chip.copy.as_ref().unwrap();
    assert_eq!(host.doorbells, 2 + EARLIER + 3 + LAUNCHES);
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
    let mut last: Vec<f32> = (0..2048).map(|i| 1.0 + (i % 7) as f32 / 8.0).collect();
    for number in 0..LAUNCHES {
        let matrix = number % MATRICES.len();
        let (rows, cols) = MATRICES[matrix];
        let bits = |at: usize| last[at % last.len()].to_bits() & 0x807f_ffff | 0x3f80_0000;
        let input: Vec<f32> = (0..cols).map(|at| f32::from_bits(bits(at))).collect();
        last = (0..rows)
            .map(|row| result_of(matrix, row, &input))
            .collect();
    }
    assert!(end.iter().copied().eq(last.iter().map(|x| x.to_bits())));

    // Every launch reads its matrix from the window and nothing else, and each
    // vector and result has the place after the last one's.
    let chip = board.chip.borrow();
    let launches = &chip.copy.as_ref().unwrap().kernels.launches[EARLIER..];
    assert_eq!(launches.len(), 3 + LAUNCHES);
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
    let get = (2 + EARLIER + 3 + LAUNCHES) % 512;
    for line in [
        "ring the doorbell for all products of one token of the model. The CPU compares each",
        "ring the doorbell for the answer: every product with a weight matrix",
        "one token, compared: ",
        " ms of them in 3 launches, ",
        " ms of them in 300 launches, ",
        " us between two looks after the PMU\n",
        " us of them while the CPU worked for itself: between looks ",
        "before, 3 of 3 have the CPU's bits. No logit of the answer is further than 0.000046 from",
        &format!("it has read {get} entries of its ring\nthe weights in high memory are as"),
    ] {
        has(board, line);
    }
    assert!(!text(board).contains("NOTE"), "{all}");
    // The copy is there and checked before anything of the GPU was touched.
    let events = board.events();
    let is_line = |e: &Event| matches!(e, Told(line) if line.contains("of the model's weights"));
    let at = events.iter().position(is_line).unwrap();
    let touched = |e: &Event| matches!(e, Read(_) | Wrote(..) | Event::Mapped);
    assert!(!events[..at].iter().any(touched));
}

fn result_of(matrix: usize, row: usize, input: &[f32]) -> f32 {
    result(matrix, row, input)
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
            "for the model: 3 launches of one token, compared, and 274 of the answer have ended \
             well. The last one: 256x1024, weights from byte 0x40000 of the copy on, its vector \
             at place 2 of 4. Its memory is place 23, and its entry of the ring 9",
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

/// In the answer nobody compares. But a wrong bit goes on to the end, where the
/// model's own words are compared with what it said before.
#[test]
fn a_wrong_number_in_the_answer_changes_its_end() {
    let (good, end) = go(None, |_| {});
    passed(&good);
    let (result, other) = go(None, |board| {
        change_kernels(board, |kernels| {
            kernels.faults = vec![(EARLIER + 200, Fault::Number(5, 1 << 20))];
        });
    });
    passed(&result);
    assert_ne!(end, other);
}

/// Memory that no launch writes is looked at after the last one.
#[test]
fn a_change_of_memory_is_found_at_the_end() {
    let last = 3 + LAUNCHES - 1;
    for (place, why) in [
        (0x100e_0004, "the vectors changed, first at byte 0x4"),
        // Of the last launch but one.
        (0x100e_a004, "the vectors changed, first at byte 0xa004"),
        (0x1020_0000, "the weights changed, first at byte 0x0"),
    ] {
        let result = fault(last, Fault::Stray(place, 1));
        failed(
            &result,
            &format!("{ANSWER}launch {}: {why}", EARLIER + last + 1),
        );
    }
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
        (Mistake::Counts, ANSWER, count, 303),
        (Mistake::CountsNothing, ANSWER, count, 303),
        (
            Mistake::TooSoon,
            COMPARED,
            "the model: it asks for a product outside of both parts",
            0,
        ),
        (
            Mistake::Outside,
            ANSWER,
            "launch 546: it cannot be made: no such part of the model's weights",
            303,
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
    // After the fifth launch of the answer: the look at its end is none after it,
    // then come two of the model.
    let all = text(&result.0);
    let line = all.lines().find(|line| line.contains("for itself: "));
    let line = line.unwrap();
    assert!(line.contains("at most 15"), "{line}");
    let after = format!(
        "between looks 2 and 3 after launch {}, in the answer",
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
    gap.in_launch = false;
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
    let far = "NOTE: A LOGIT FURTHER THAN 0.001000. A PRODUCT OF THE ANSWER MAY BE WRONG";
    for (mistake, line, notes) in [
        (Mistake::OtherBits, "2 of 3 have", [true, false]),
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
    let time = {
        let chip = good.0.chip.borrow();
        let is_access = |event: &&Event| matches!(event, Read(_) | Wrote(..));
        let accesses = chip.events.iter().filter(is_access);
        let bells = accesses.zip(&chip.times).filter(|(e, _)| **e == DOORBELL);
        let times: Vec<u64> = bells.map(|(_, time)| *time).collect();
        times[times.len() - 100]
    };
    let begun = 3 + LAUNCHES - 99;
    let (result, _) = go(None, |board| board.refuse_at = Some((time, Reason::TooHot)));
    failed(
        &result,
        &format!("{ANSWER}no new work is accepted: the chip is too hot"),
    );
    assert_eq!(bells(&result.0), begun);
    has(&result.0, "its doorbell was not rung, ");
    let (result, _) = go(None, |board| {
        board.stop_at = Some((time, Reason::FanStopped))
    });
    failed(&result, &format!("{ANSWER}told to stop: the fan"));
    let (result, _) = go(None, |board| {
        board.boundary_takes = 400_000;
        board.boundary_slow_from = time;
    });
    // Here the board itself is slow, so nobody looks after the PMU in time.
    assert_eq!(result.1, Err(UNKNOWN));
    has(
        &result.0,
        format!("Step 10 has failed {ANSWER}it took longer than 60000 ms"),
    );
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
