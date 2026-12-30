// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The memory and the numbers of step 9: matrices of the sizes in IBM Granite
//! 4.0 350M, vectors, and what the CPU says their products are. Nothing here
//! needs the board; the launches are in `matrix_run.rs`.
//!
//! **The numbers are made up,** by a formula, so that the CPU's answer is exact.
//! A weight is a BF16 with an exponent of 118 to 125, an input an `f32` with
//! 126 or 127. So every product is a multiple of 2^-40 below 1, and a sum of
//! 2048 of them needs 51 bits: an `f64` holds it without an error.
//!
//! **What decides:** each result may be off by what the kernel's roundings can
//! make at most, and not more. Whether its bits are those that the CPU gets in
//! the same order is always looked at, and told.
//!
//! **The formula knows no layout.** Memory is filled word by word. The CPU's
//! answer finds a weight by row and column, by its own statement of where the
//! kernel must look for it. So a kernel with another layout gives other results.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt;
use core::ops::Range;

use super::channel::{mix, Contents, What};
use super::context_walk::{CheckedChannel, Work};
use super::image::{Image, Kind};
use super::launch::Argument;
use super::launch_walk::CheckedLaunch;
use super::page_tables::{Rights, Tables};
use super::region::{Ours, Piece, Region, PAGE};
use super::regs;
use super::vector::{Grid, Vector, Wrong};

/// The kernel, `mv_panel` in `gpu-kernels/src/lib.rs`.
pub(super) const PRODUCT: &str = "mv_panel";
/// Rows of a panel, and threads of a block, each with a row of its own.
const PANEL: usize = 32;
const THREADS: u32 = 128;

/// A matrix by its size. The only place that makes bytes of rows and columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Shape {
    pub rows: u32,
    pub cols: u32,
}

const fn shape(rows: u32, cols: u32) -> Shape {
    Shape { rows, cols }
}

/// Granite's: keys and values; queries and the way out of the attention; into
/// and out of the MLP; a sixteenth of the head.
pub(super) const SHAPES: [Shape; 5] = [
    shape(256, 1024),
    shape(1024, 1024),
    shape(4096, 1024),
    shape(1024, 2048),
    shape(6272, 1024),
];
/// The rows of the largest.
pub(super) const MOST_ROWS: u32 = 6272;

impl Shape {
    pub const fn weight_bytes(self) -> usize {
        self.rows as usize * self.cols as usize * 2
    }
    const fn input_bytes(self) -> usize {
        self.cols as usize * 4
    }
    const fn result_bytes(self) -> usize {
        self.rows as usize * 4
    }
    pub const fn grid(self) -> Grid {
        Grid {
            blocks: [self.rows / THREADS, 1, 1],
            threads: [THREADS, 1, 1],
        }
    }
}

impl fmt::Display for Shape {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}x{}", self.rows, self.cols)
    }
}

/// The content of `\gpu\matrix.txt` is at most this long, with blanks.
pub const MAX_MATRIX_FILE: usize = 16;

/// Whether the file, `None` if there is none, asks for what this image can do
/// in step 9: case 1, the products of made-up numbers. Two more cases are
/// planned. Somebody who asks for one of them must not get this one.
pub fn parse_matrix(content: Option<&[u8]>) -> Result<(), &'static str> {
    match content.map(|content| (content.len() <= MAX_MATRIX_FILE, content.trim_ascii())) {
        None | Some((true, b"1")) => Ok(()),
        Some((true, b"2" | b"3")) => Err("cases 2 and 3 are not in this image"),
        Some(_) => Err("the file for step 9 must say 1"),
    }
}

/// Vectors, and the numbers of each.
pub(super) const VECTORS: usize = 4;
const LONGEST: usize = 2048;

/// Weights and inputs, other ones in every boot.
#[derive(Debug, Clone, Copy)]
pub(super) struct Numbers {
    seed: u64,
}

impl Numbers {
    pub const fn new(seed: u64) -> Self {
        Self { seed }
    }

    /// Word `at` of the weights' memory: four BF16, by their place alone.
    pub const fn word(self, at: usize) -> u64 {
        // No carry from one to the next: 118 + 7 is the largest exponent.
        (mix(self.seed.wrapping_add(at as u64)) & regs::WEIGHT_BITS) + regs::WEIGHT_BASE
    }

    /// The bits of number `at` of a vector.
    pub const fn input(self, vector: usize, at: usize) -> u32 {
        let place = (1 << 40) + ((vector as u64) << 20) + at as u64;
        (mix(self.seed.wrapping_add(place)) as u32 & regs::FACTOR_BITS) + regs::FACTOR_BASE
    }

    /// A weight by row and column. In panels of 32 rows, each four columns of
    /// one row are a word, and the words of the 32 rows follow each other.
    fn four(self, shape: Shape, row: usize, col: usize) -> [f32; 4] {
        let panel = row / PANEL * (shape.cols as usize / 4) * PANEL;
        let word = self.word(panel + col / 4 * PANEL + row % PANEL);
        [0, 16, 32, 48].map(|shift| f32::from_bits((word >> shift) as u16 as u32 * (1 << 16)))
    }
}

/// What the CPU says of one row: the kernel's result in its own order, the
/// exact one, and the sum of the products without their signs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Answer {
    pub result: f32,
    pub exact: f64,
    pub size: f64,
}

/// One row with all vectors.
fn answers(numbers: Numbers, shape: Shape, row: usize, inputs: &[f32]) -> [Answer; VECTORS] {
    let mut sums = [[0f32; 4]; VECTORS];
    let mut both = [[0f64; 2]; VECTORS];
    for col in (0..shape.cols as usize).step_by(4) {
        let weights = numbers.four(shape, row, col);
        let inputs = inputs.chunks_exact(LONGEST);
        for ((sums, both), input) in sums.iter_mut().zip(&mut both).zip(inputs) {
            let input = input[col..].iter();
            for ((sum, weight), x) in sums.iter_mut().zip(weights).zip(input) {
                let product = f64::from(weight) * f64::from(*x);
                // Exact until here, so it is rounded once, as the kernel does.
                *sum = (product + f64::from(*sum)) as f32;
                both[0] += product;
                both[1] += if product < 0.0 { -product } else { product };
            }
        }
    }
    let mut all = [Answer {
        result: 0.0,
        exact: 0.0,
        size: 0.0,
    }; VECTORS];
    for ((answer, [a, b, c, d]), [exact, size]) in all.iter_mut().zip(sums).zip(both) {
        *answer = Answer {
            result: (a + b) + (c + d),
            exact,
            size,
        };
    }
    all
}

/// How far a result may be off, as a part of [`Answer::size`]. A product goes
/// through at most `cols / 4` fused steps and two sums, and each rounds once by
/// a part of 2^-24 at most.
pub(super) fn limit(cols: u32) -> f64 {
    let error = f64::from(cols / 4 + 2) / 16_777_216.0;
    error / (1.0 - error)
}

impl Answer {
    /// Whether these bits are near enough. Not a number is not.
    pub fn accepts(&self, bits: u32, limit: f64) -> bool {
        let off = f64::from(f32::from_bits(bits)) - self.exact;
        (-off).max(off) <= limit * self.size
    }
}

/// One launch: which of [`SHAPES`], with which vector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Task {
    pub shape: usize,
    pub vector: usize,
}

/// How many of the results that are near enough have other bits than the CPU's,
/// and the first of them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Bits {
    pub other: usize,
    pub first: usize,
}

/// More about wrong results, for the report.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Detail {
    pub shape: Shape,
    pub vector: usize,
    pub row: usize,
    pub found: u32,
    pub answer: Answer,
    /// How far off it may be.
    pub most: f64,
    /// How many are wrong, and in how many blocks of threads.
    pub count: usize,
    pub blocks: usize,
    /// All results are those of this vector.
    pub fits: Option<usize>,
}

/// Whether an image has the kernel of step 9, as we know it.
pub fn check_kernel(image: &Image<'_>) -> Result<(), &'static str> {
    use Kind::{Address, Number};
    let kernel = image.kernel(PRODUCT).ok_or("there is no mv_panel in it")?;
    let wanted = [Address, Address, Address, Number, Number];
    if !kernel.parameters().eq(wanted) {
        return Err("mv_panel has other parameters");
    }
    if kernel.shared() != 0 || kernel.barriers() != 0 {
        return Err("mv_panel has shared memory or barriers");
    }
    let code = |name| image.kernel(name).map_or(0, |kernel| kernel.code().len());
    let names = super::vector::PROGRAMS.into_iter().chain([PRODUCT]);
    let bytes = names.map(|name| code(name).next_multiple_of(regs::PROGRAM_ALIGN));
    if bytes.sum::<usize>() as u64 > regs::CODE_PAGES * PAGE {
        return Err("mv_panel is too long");
    }
    Ok(())
}

/// Places for results: a page before, eight pages with the result at their
/// beginning, and a page behind.
const PLACES: usize = 2;
const PLACE_BYTES: usize = 10 * PAGE as usize;
const RESULT_AT: usize = PAGE as usize;

/// Bytes that are written or compared at once: few enough for one turn.
pub(super) const PART: usize = 1 << 20;
/// Rows that the CPU works out at once. The PMU wants a look every 100 ms, and
/// QEMU, slow as it is with these numbers, needs some 10 ms for the longest 32.
pub(super) const ROWS_AT_ONCE: usize = 32;

/// The memory of step 9, in the channel's tables from the start.
pub(super) struct Matrix {
    weights: Piece,
    inputs: Piece,
    results: Piece,
    contents: Contents,
    numbers: Numbers,
    /// A test may take fewer rows.
    most_rows: u32,
    /// For each shape, row after row.
    answers: [Vec<[Answer; VECTORS]>; SHAPES.len()],
    /// The numbers of [`Self::inputs`], one vector after the other.
    own: Vec<f32>,
    /// What was asked for last at each place.
    places: [Option<Task>; PLACES],
    begun: usize,
}

/// The launch that a doorbell may start.
pub(super) struct Ready {
    pub launch: CheckedLaunch<'static>,
    pub place: usize,
}

const fn result_of(place: usize) -> usize {
    place * PLACE_BYTES + RESULT_AT
}

const NONE: &str = "there is no memory left";
const NO_PLACE: Wrong = Wrong::Asked("no place for its results");

impl Matrix {
    /// Take the memory, and show it to the channel, whose tables nobody has
    /// checked yet. It is filled later: see [`Self::fill`].
    #[inline(never)]
    pub fn make(
        region: &mut Region,
        tables: &mut Tables,
        contents: Contents,
        most_rows: u32,
    ) -> Result<Box<Self>, &'static str> {
        let mut take = |pages| region.take(pages * PAGE, PAGE).ok_or(NONE);
        let weights = take(regs::WEIGHT_PAGES)?;
        let (inputs, results) = (take(regs::FACTOR_PAGES)?, take(regs::PRODUCT_PAGES)?);
        tables.map(&weights, regs::WEIGHTS_PLACE, Rights::READ)?;
        tables.map(&inputs, regs::FACTORS_PLACE, Rights::READ)?;
        tables.map(&results, regs::PRODUCTS_PLACE, Rights::READ_WRITE)?;
        if most_rows == 0 || !most_rows.is_multiple_of(THREADS) {
            return Err("a matrix of rows that do not fill their blocks");
        }
        // Not one that this memory has for something else.
        let numbers = Numbers::new(contents.long(What::Second, 1 << 30));
        // Never as an array: its 32 KiB would lie on UEFI's stack first.
        let mut own = Vec::new();
        own.try_reserve_exact(VECTORS * LONGEST).map_err(|_| NONE)?;
        for vector in 0..VECTORS {
            let numbers = (0..LONGEST).map(|at| f32::from_bits(numbers.input(vector, at)));
            own.extend(numbers);
        }
        Ok(Box::new(Self {
            weights,
            inputs,
            results,
            contents,
            numbers,
            most_rows,
            answers: [const { Vec::new() }; SHAPES.len()],
            own,
            places: [None; PLACES],
            begun: 0,
        }))
    }

    /// For the check of the channel's tables.
    pub const fn shown(&self) -> [Work; 3] {
        const fn work(piece: &Piece, place: u64, write: bool) -> Work {
            Work {
                memory: piece.memory(),
                place,
                write,
            }
        }
        [
            work(&self.weights, regs::WEIGHTS_PLACE, false),
            work(&self.inputs, regs::FACTORS_PLACE, false),
            work(&self.results, regs::PRODUCTS_PLACE, true),
        ]
    }

    /// Launches for which something was written.
    pub const fn begun(&self) -> usize {
        self.begun
    }

    pub fn shape(&self, number: usize) -> Shape {
        let shape = SHAPES[number];
        Shape {
            rows: shape.rows.min(self.most_rows),
            ..shape
        }
    }

    /// The weights' memory in parts of [`PART`] bytes.
    pub fn parts(&self) -> impl Iterator<Item = usize> + use<> {
        (0..self.weights.length() as usize).step_by(PART)
    }

    fn part(&self, start: usize) -> Range<usize> {
        start..(start + PART).min(self.weights.length() as usize)
    }

    /// Fill a part of the weights. The GPU has the address of this memory, and
    /// nothing that it was told to do reads it yet.
    pub fn fill(&mut self, start: usize, mut clean: impl FnMut(Ours)) -> Result<(), Wrong> {
        let part = self.part(start);
        let bytes = self.weights.bytes()[part.clone()].chunks_exact_mut(8);
        for (at, bytes) in (start / 8..).zip(bytes) {
            bytes.copy_from_slice(&self.numbers.word(at).to_le_bytes());
        }
        clean(self.weights.part(part.start, part.len()).ok_or(NO_PLACE)?);
        Ok(())
    }

    /// The same for the vectors, and the pattern where the results come.
    pub fn fill_rest(&mut self, mut clean: impl FnMut(Ours)) {
        let long = |contents: Contents, at: usize| contents.long(What::Bands, at).to_le_bytes();
        for piece in [&mut self.inputs, &mut self.results] {
            for (number, bytes) in piece.bytes().chunks_exact_mut(8).enumerate() {
                bytes.copy_from_slice(&long(self.contents, number * 8));
            }
        }
        let numbers = &self.own;
        let bytes = self.inputs.bytes().chunks_exact_mut(4);
        for (bytes, number) in bytes.zip(numbers) {
            bytes.copy_from_slice(&number.to_le_bytes());
        }
        clean(self.inputs.memory());
        clean(self.results.memory());
    }

    /// Work out the next rows of the CPU's answers. False when all are there.
    /// Only while the GPU does nothing: both share one memory.
    pub fn work_out(&mut self) -> Result<bool, &'static str> {
        for number in 0..SHAPES.len() {
            let shape = self.shape(number);
            let rows = shape.rows as usize;
            let there = self.answers[number].len();
            if there == rows {
                continue;
            }
            let known = &mut self.answers[number];
            known.try_reserve_exact(rows - there).map_err(|_| NONE)?;
            for row in there..rows.min(there + ROWS_AT_ONCE) {
                known.push(answers(self.numbers, shape, row, &self.own));
            }
            return Ok(true);
        }
        Ok(false)
    }

    /// Get everything ready for the next launch, and look at it.
    pub fn prepare(
        &mut self,
        task: Task,
        vector: &mut Vector,
        channel: &mut CheckedChannel,
        mut clean: impl FnMut(Ours),
    ) -> Result<Ready, Wrong> {
        let shape = self.shape(task.shape);
        let place = self.begun % PLACES;
        let start = result_of(place);
        let answers = &self.answers[task.shape];
        if answers.len() != shape.rows as usize || task.vector >= VECTORS {
            return Err(Wrong::Asked("nobody has worked out what it must give"));
        }
        let bytes = place * PLACE_BYTES..(place + 1) * PLACE_BYTES;
        // Also what a larger result has left behind the end of this one.
        for at in (bytes.start..bytes.end).step_by(8) {
            let long = self.contents.long(What::Bands, at);
            let put = [(at, long as u32), (at + 4, (long >> 32) as u32)]
                .into_iter()
                .try_for_each(|(at, word)| self.results.put(at, word));
            put.ok_or(NO_PLACE)?;
        }
        for (at, answer) in (start..).step_by(4).zip(answers) {
            let wanted = answer[task.vector].result.to_bits();
            self.results.put(at, !wanted).ok_or(NO_PLACE)?;
        }
        clean(
            self.results
                .part(bytes.start, PLACE_BYTES)
                .ok_or(NO_PLACE)?,
        );
        self.places[place] = Some(task);
        self.begun += 1;

        let input = LONGEST * 4 * task.vector;
        let arguments = [
            Argument::Input {
                place: regs::WEIGHTS_PLACE,
                bytes: shape.weight_bytes() as u64,
            },
            Argument::Input {
                place: regs::FACTORS_PLACE + input as u64,
                bytes: shape.input_bytes() as u64,
            },
            Argument::Output {
                place: regs::PRODUCTS_PLACE + start as u64,
                bytes: shape.result_bytes() as u64,
            },
            Argument::Number(shape.rows),
            Argument::Number(shape.cols),
        ];
        let data = [&self.weights, &self.inputs, &self.results];
        let around = channel.around(&data);
        let launch = vector.prepare_other(PRODUCT, shape.grid(), &arguments, around, clean)?;
        Ok(Ready { launch, place })
    }

    fn found(&self, place: usize, row: usize) -> u32 {
        let word = self.results.view().word(result_of(place) + row * 4);
        word.unwrap_or(0)
    }

    fn task(&self, place: usize) -> Result<(Task, Shape), Wrong> {
        let task = self.places.get(place).copied().flatten().ok_or(NO_PLACE)?;
        Ok((task, self.shape(task.shape)))
    }

    /// Compare all results at a place. Clean and invalidate before.
    pub fn compare(&self, place: usize) -> Result<Bits, Wrong> {
        let (task, shape) = self.task(place)?;
        let limit = limit(shape.cols);
        let answers = &self.answers[task.shape];
        let (mut bits, mut wrong) = (Bits::default(), None);
        let (mut count, mut untouched) = (0, 0);
        for (row, answer) in answers.iter().enumerate() {
            let answer = &answer[task.vector];
            let (found, wanted) = (self.found(place, row), answer.result.to_bits());
            if found == wanted {
                continue;
            }
            untouched += usize::from(found == !wanted);
            if !answer.accepts(found, limit) {
                count += 1;
                wrong = wrong.or(Some((row, found, wanted)));
                continue;
            }
            if bits.other == 0 {
                bits.first = row;
            }
            bits.other += 1;
        }
        match wrong {
            _ if untouched == answers.len() => Err(Wrong::Nothing),
            Some((row, found, wanted)) => {
                Err(Wrong::Rows([count, answers.len(), row], found, wanted))
            }
            None => Ok(bits),
        }
    }

    /// The same after the chip had more time.
    pub fn compare_again(&self, place: usize, mut clean: impl FnMut(Ours)) -> Result<(), Wrong> {
        let part = self.results.part(place * PLACE_BYTES, PLACE_BYTES);
        clean(part.ok_or(NO_PLACE)?);
        self.compare(place).map(|_| ())
    }

    /// What can be said about wrong results.
    pub fn detail(&self, place: usize) -> Option<Detail> {
        let (task, shape) = self.task(place).ok()?;
        let limit = limit(shape.cols);
        let answers = &self.answers[task.shape];
        let is_right = |row: usize, vector: usize| {
            let answer = answers.get(row).map(|answer| &answer[vector]);
            answer.is_some_and(|answer| answer.accepts(self.found(place, row), limit))
        };
        let wrong = |row: &usize| !is_right(*row, task.vector);
        let row = (0..answers.len()).find(wrong)?;
        let answer = answers.get(row)?[task.vector];
        let of_block = |block: &usize| {
            let first = block * THREADS as usize;
            (first..first + THREADS as usize).any(|row| wrong(&row))
        };
        Some(Detail {
            shape,
            vector: task.vector,
            row,
            found: self.found(place, row),
            answer,
            most: limit * answer.size,
            count: (0..answers.len()).filter(wrong).count(),
            blocks: (0..answers.len() / THREADS as usize)
                .filter(of_block)
                .count(),
            fits: (0..VECTORS)
                .filter(|vector| *vector != task.vector)
                .find(|vector| (0..answers.len()).all(|row| is_right(row, *vector))),
        })
    }

    /// The memory before and behind a result.
    pub fn look_beside(&self, place: usize, mut clean: impl FnMut(Ours)) -> Result<(), Wrong> {
        let part = self.results.part(place * PLACE_BYTES, PLACE_BYTES);
        clean(part.ok_or(NO_PLACE)?);
        self.beside(place)
    }

    fn beside(&self, place: usize) -> Result<(), Wrong> {
        let all = place * PLACE_BYTES..(place + 1) * PLACE_BYTES;
        let result = match self.places[place] {
            Some(task) => {
                let start = result_of(place);
                start..start + self.shape(task.shape).result_bytes()
            }
            None => all.start..all.start,
        };
        let view = self.results.view();
        for band in [all.start..result.start, result.end..all.end] {
            if let Some(at) = self.contents.difference(&view, What::Bands, band) {
                return Err(Wrong::Changed("the memory beside the products", at));
            }
        }
        Ok(())
    }

    /// Whether a part of the weights is as it was written.
    pub fn look_at_weights(&self, start: usize, mut clean: impl FnMut(Ours)) -> Result<(), Wrong> {
        let part = self.part(start);
        clean(self.weights.part(part.start, part.len()).ok_or(NO_PLACE)?);
        let view = self.weights.view();
        let mut all = part.step_by(8);
        match all.find(|at| view.long(*at) != Some(self.numbers.word(at / 8))) {
            Some(at) => Err(Wrong::Changed("the weights", at)),
            None => Ok(()),
        }
    }

    /// The vectors, and everything beside the results.
    pub fn look_at_rest(&self, mut clean: impl FnMut(Ours)) -> Result<(), Wrong> {
        clean(self.inputs.memory());
        let view = self.inputs.view();
        let numbers = (0..).step_by(4).zip(&self.own);
        let end = VECTORS * LONGEST * 4;
        for (at, number) in numbers {
            if view.word(at) != Some(number.to_bits()) {
                return Err(Wrong::Changed("the vectors", at));
            }
        }
        let rest = self
            .contents
            .difference(&view, What::Bands, end..view.length());
        if let Some(at) = rest {
            return Err(Wrong::Changed("the vectors", at));
        }
        clean(self.results.memory());
        (0..PLACES).try_for_each(|place| self.beside(place))
    }

    /// For the report: the place of the last result for the GPU, its first four
    /// words, and what they are on the CPU.
    pub fn last(&self, mut clean: impl FnMut(Ours)) -> Option<(u64, [u32; 4], [u32; 4])> {
        let place = self.begun.checked_sub(1)? % PLACES;
        let (task, _) = self.task(place).ok()?;
        clean(self.results.part(place * PLACE_BYTES, PLACE_BYTES)?);
        let answers = self.answers[task.shape].get(..4)?;
        let words = [0, 1, 2, 3].map(|row| self.found(place, row));
        let wanted = [0, 1, 2, 3].map(|row| answers[row][task.vector].result.to_bits());
        let start = regs::PRODUCTS_PLACE + result_of(place) as u64;
        Some((start, words, wanted))
    }
}
