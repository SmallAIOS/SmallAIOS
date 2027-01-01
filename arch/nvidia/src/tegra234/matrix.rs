// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The memory and the numbers of step 9: matrices of the sizes in IBM Granite
//! 4.0 350M, vectors, and what the CPU says their products are. Nothing here
//! needs the board; the launches are in `matrix_run.rs`.
//!
//! **Three cases,** one in a boot. Each has the shapes of case 1 or a part of
//! them. Case 2 gives each launch a vector that the CPU has just written to a
//! place used before, and case 3 reads its weights from the window in high
//! memory, in tiles of [`TILE`].
//!
//! **Step 10** uses the same places for vectors and results, with a model's
//! weights in the window and vectors that the model gives: [`Matrix::prepare_given`].
//! Nobody knows its results before. So where they come is no number until the
//! kernel writes one, and [`Matrix::given`] looks for that. Everything else is
//! looked at as in step 9.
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

use super::answer::Model;
use super::channel::{mix, Contents, What};
use super::context_walk::{CheckedChannel, Work};
use super::image::{Image, Kind};
use super::launch::Argument;
use super::launch_walk::CheckedLaunch;
use super::page_tables::{Rights, Tables};
use super::region::{Ours, Piece, Region, PAGE};
use super::regs;
use super::steps::{Board, Failure};
use super::vector::{Grid, Last, Vector, Wrong};
use super::weights::Weights;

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
/// Case 3 takes the window apart like this: 45 of them fill it.
pub(super) const TILE: Shape = shape(7680, 1024);
/// The most rows of a matrix on a real board, which makes none smaller. Tests
/// of the real sizes use this and no number of their own: on 2026-12-30 it was
/// 6272, those tests said 7680, and only the board found out.
pub const MOST_ROWS: u32 = TILE.rows;
/// How long case 2 goes on.
pub const MINUTE_SECONDS: u64 = 60;
const _: () = {
    let mut number = 0;
    while number < SHAPES.len() {
        assert!(SHAPES[number].rows <= MOST_ROWS);
        number += 1;
    }
    assert!(super::region::WINDOW.is_multiple_of(TILE.weight_bytes() as u64));
    assert!(super::region::WINDOW / TILE.weight_bytes() as u64 == 45);
};

/// Launches of case 1 for each shape in its third part, and in its fourth part.
pub(super) const EACH: usize = 5;
pub(super) const LARGEST: usize = 10;
/// All of them.
pub(super) const PRODUCTS: usize = 1 + SHAPES.len() + EACH * SHAPES.len() + LARGEST;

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

/// What step 9 does. One of them in a boot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Case {
    /// 1: products of each shape, 41 launches.
    Products,
    /// 2: the same, and then for a minute the launches of Granite's tokens.
    Minute,
    /// 3: weights in high memory, each byte of them once.
    Window,
}

/// The case that the file asks for. `None`, no file, is case 1. Somebody who
/// writes something else must not get a case that he did not mean.
pub fn parse_matrix(content: Option<&[u8]>) -> Result<Case, &'static str> {
    match content.map(|content| (content.len() <= MAX_MATRIX_FILE, content.trim_ascii())) {
        None | Some((true, b"1")) => Ok(Case::Products),
        Some((true, b"2")) => Ok(Case::Minute),
        Some((true, b"3")) => Ok(Case::Window),
        Some(_) => Err("the file for step 9 must say 1, 2 or 3"),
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

    /// The weights alone, counted from word `at` on.
    const fn weights_from(self, at: usize) -> Self {
        Self::new(self.seed.wrapping_add(at as u64))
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

/// One row with `N` vectors, which follow each other in `inputs`.
fn answers<const N: usize>(
    numbers: Numbers,
    shape: Shape,
    row: usize,
    inputs: &[f32],
) -> [Answer; N] {
    let mut sums = [[0f32; 4]; N];
    let mut both = [[0f64; 2]; N];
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
    }; N];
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

/// Which weights a launch reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    /// A matrix of this one of [`SHAPES`], in the region.
    Region(usize),
    /// This tile of the window.
    Tile(usize),
    /// Step 10: weights of the model, from this byte of its copy on.
    Model(usize, Shape),
}

/// One launch: which matrix, with which vector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Task {
    pub from: Source,
    pub vector: usize,
    /// The CPU writes the vector to this one of [`COPIES`] places first. `None`:
    /// it is read where it has been from the start.
    pub copy: Option<usize>,
}

/// Places for vectors that the CPU writes again and again, behind the vectors.
pub(super) const COPIES: usize = 4;
const VECTOR_BYTES: usize = LONGEST * 4;

/// The weights of case 3, and the formula they were made with. Those of a model
/// in step 10 have none.
#[derive(Debug)]
pub(super) struct Filled {
    weights: Weights,
    numbers: Option<Numbers>,
}

/// The vector that the CPU wrote last to a place for one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Copied {
    /// This one of [`VECTORS`].
    Own(usize),
    /// One of the model's: see [`Matrix::given`].
    Given,
}

/// Fill the window with made-up weights, before step 1. `None` if there is no
/// window.
#[inline(never)]
pub(super) fn fill_window<B: Board>(board: &mut B) -> Result<Option<Filled>, Failure> {
    let start = board.now();
    // Other numbers than those in the region.
    let numbers = Numbers::new(mix(start | 1 << 63));
    let Some(weights) = Weights::fill(board, |at| numbers.word(at))? else {
        return Ok(None);
    };
    let took = board.now().wrapping_sub(start) * 1000 / board.frequency();
    let (address, bytes) = (weights.piece().address(), weights.piece().length());
    board.say(format_args!(
        "{bytes} bytes of made-up weights in high memory, from {address:#x} on: written and read \
         again in {took} ms"
    ));
    let numbers = Some(numbers);
    Ok(Some(Filled { weights, numbers }))
}

/// Put the weights of a model into the window, before step 1, and have the
/// model look at them there. `None` if there is no window.
#[inline(never)]
pub(super) fn copy_model<B: Board>(
    board: &mut B,
    model: &dyn Model,
) -> Result<Option<Filled>, Failure> {
    let start = board.now();
    let mut why = None;
    let weights = Weights::copy_in(board, model, &mut why);
    if let Some(why) = why {
        board.say(format_args!("the weights in high memory: {why}"));
    }
    let Some(weights) = weights? else {
        return Ok(None);
    };
    let took = board.now().wrapping_sub(start) * 1000 / board.frequency();
    let (address, bytes) = (weights.piece().address(), model.bytes());
    board.say(format_args!(
        "{bytes} bytes of the model's weights in high memory, from {address:#x} on: written in \
         the kernel's order, and each found at its place, in {took} ms"
    ));
    let numbers = None;
    Ok(Some(Filled { weights, numbers }))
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
    case: Case,
    /// For each shape, row after row.
    answers: [Vec<[Answer; VECTORS]>; SHAPES.len()],
    /// Case 3: the weights in high memory.
    window: Option<Filled>,
    /// For the tile and the vector of the next launch, row after row.
    of_tile: Vec<Answer>,
    tile: Option<(usize, usize)>,
    /// The numbers of [`Self::inputs`], one vector after the other.
    own: Vec<f32>,
    /// Which vector is at each place for one, none before the first.
    copies: [Option<Copied>; COPIES],
    /// Step 10: the bits of the last vector of a model at each of these places,
    /// one after the other, and how many there were.
    vectors: Vec<u32>,
    given: usize,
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
        case: Case,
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
            case,
            answers: [const { Vec::new() }; SHAPES.len()],
            window: None,
            of_tile: Vec::new(),
            tile: None,
            own,
            copies: [None; COPIES],
            vectors: Vec::new(),
            given: 0,
            places: [None; PLACES],
            begun: 0,
        }))
    }

    /// Show the window to the channel, whose tables nobody has checked yet.
    /// `between` is called after every 2 MiB.
    #[inline(never)]
    pub fn show_window(
        &mut self,
        filled: Filled,
        tables: &mut Tables,
        between: impl FnMut(),
    ) -> Result<(), &'static str> {
        let piece = filled.weights.piece();
        let tile = self.tile().weight_bytes() as u64;
        if filled.numbers.is_some() && !piece.length().is_multiple_of(tile) {
            return Err("a window that is not a whole number of tiles");
        }
        tables.map_long(piece, regs::WINDOW_PLACE, Rights::READ, between)?;
        self.window = Some(filled);
        Ok(())
    }

    /// For the check of the channel's tables.
    pub fn shown(&self) -> impl Iterator<Item = Work> + use<'_> {
        let work = |piece: &Piece, place, write| Work {
            memory: piece.memory(),
            place,
            write,
        };
        let window = self.window.as_ref();
        [
            work(&self.weights, regs::WEIGHTS_PLACE, false),
            work(&self.inputs, regs::FACTORS_PLACE, false),
            work(&self.results, regs::PRODUCTS_PLACE, true),
        ]
        .into_iter()
        .chain(window.map(move |filled| work(filled.weights.piece(), regs::WINDOW_PLACE, false)))
    }

    /// The weights in high memory.
    pub fn window(&self) -> Option<&Weights> {
        self.window.as_ref().map(|filled| &filled.weights)
    }

    /// Launches of this case. In case 2 the minute says how many there are, and in
    /// step 10 the model.
    pub fn planned(&self) -> usize {
        match self.case {
            Case::Products | Case::Minute => self.begun.max(PRODUCTS),
            Case::Window => 1 + self.tiles(),
        }
    }

    /// Launches for which something was written.
    pub const fn begun(&self) -> usize {
        self.begun
    }

    fn of_most(&self, shape: Shape) -> Shape {
        Shape {
            rows: shape.rows.min(self.most_rows),
            ..shape
        }
    }

    pub fn shape(&self, number: usize) -> Shape {
        self.of_most(SHAPES[number])
    }

    pub fn tile(&self) -> Shape {
        self.of_most(TILE)
    }

    pub fn tiles(&self) -> usize {
        let bytes = self.window().map_or(0, |weights| weights.piece().length());
        bytes as usize / self.tile().weight_bytes()
    }

    pub fn shape_of(&self, from: Source) -> Shape {
        match from {
            Source::Region(number) => self.shape(number),
            Source::Tile(_) => self.tile(),
            Source::Model(_, shape) => shape,
        }
    }

    /// What the CPU says, if it has worked it out.
    fn answer(&self, from: Source, vector: usize, row: usize) -> Option<&Answer> {
        match from {
            Source::Region(number) => self.answers.get(number)?.get(row)?.get(vector),
            Source::Tile(tile) if self.tile == Some((tile, vector)) => self.of_tile.get(row),
            Source::Tile(_) | Source::Model(..) => None,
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
        // Case 3 has only one launch of them.
        let shapes = if self.case == Case::Window {
            1
        } else {
            SHAPES.len()
        };
        for number in 0..shapes {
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

    /// The same for one tile of the window and one vector, right before their
    /// launch.
    pub fn work_out_tile(&mut self, tile: usize, vector: usize) -> Result<bool, &'static str> {
        let shape = self.tile();
        let rows = shape.rows as usize;
        let window = self.window.as_ref().ok_or("there is no window")?;
        if self.tile != Some((tile, vector)) {
            self.of_tile.clear();
            self.of_tile.try_reserve_exact(rows).map_err(|_| NONE)?;
            self.tile = Some((tile, vector));
        }
        let there = self.of_tile.len();
        if there == rows {
            return Ok(false);
        }
        let numbers = window
            .numbers
            .ok_or("these weights are no formula's")?
            .weights_from(tile * (shape.weight_bytes() / 8));
        let input = self.own.get(vector * LONGEST..).unwrap_or_default();
        for row in there..rows.min(there + ROWS_AT_ONCE) {
            let [answer] = answers(numbers, shape, row, input);
            self.of_tile.push(answer);
        }
        Ok(true)
    }

    /// Write a vector to a place for one, whatever was there. The GPU does
    /// nothing meanwhile, or nobody could prepare a launch.
    fn copy(&mut self, copy: usize, vector: usize, clean: &mut impl FnMut(Ours)) -> Option<()> {
        *self.copies.get_mut(copy)? = Some(Copied::Own(vector));
        let start = (VECTORS + copy) * VECTOR_BYTES;
        let numbers = self.own.get(vector * LONGEST..)?.iter().take(LONGEST);
        for (at, number) in (start..).step_by(4).zip(numbers) {
            self.inputs.put(at, number.to_bits())?;
        }
        clean(self.inputs.part(start, VECTOR_BYTES)?);
        Some(())
    }

    /// Get everything ready for the next launch, and look at it.
    pub fn prepare(
        &mut self,
        task: Task,
        vector: &mut Vector,
        channel: &mut CheckedChannel,
        mut clean: impl FnMut(Ours),
    ) -> Result<Ready, Wrong> {
        let shape = self.shape_of(task.from);
        let place = self.begun % PLACES;
        let start = result_of(place);
        let rows = shape.rows as usize;
        let last = self.answer(task.from, task.vector, rows - 1);
        if last.is_none() || task.vector >= VECTORS {
            return Err(Wrong::Asked("nobody has worked out what it must give"));
        }
        if let Some(copy) = task.copy {
            self.copy(copy, task.vector, &mut clean)
                .ok_or(Wrong::Asked("no place for its vector"))?;
        }
        self.cover(place)?;
        for (row, at) in (start..).step_by(4).take(rows).enumerate() {
            let answer = self.answer(task.from, task.vector, row).ok_or(NO_PLACE)?;
            let wanted = answer.result.to_bits();
            self.results.put(at, !wanted).ok_or(NO_PLACE)?;
        }
        let input = task.copy.map_or(task.vector, |copy| VECTORS + copy);
        self.launch(task, place, input, vector, channel, clean)
    }

    /// The memory around the results of the next launch, and of what an earlier
    /// one has left there.
    fn cover(&mut self, place: usize) -> Result<(), Wrong> {
        let bytes = place * PLACE_BYTES..(place + 1) * PLACE_BYTES;
        // Also what a larger result has left behind the end of this one.
        for at in (bytes.start..bytes.end).step_by(8) {
            let long = self.contents.long(What::Bands, at);
            let put = [(at, long as u32), (at + 4, (long >> 32) as u32)]
                .into_iter()
                .try_for_each(|(at, word)| self.results.put(at, word));
            put.ok_or(NO_PLACE)?;
        }
        Ok(())
    }

    /// The same for weights of the model and a vector that it gives. The vectors
    /// of four launches in a row have places of their own.
    pub fn prepare_given(
        &mut self,
        (from, shape): (usize, Shape),
        input: &[f32],
        vector: &mut Vector,
        channel: &mut CheckedChannel,
        mut clean: impl FnMut(Ours),
    ) -> Result<Ready, Wrong> {
        let end = from as u64 + shape.weight_bytes() as u64;
        let window = self.window().map_or(0, |weights| weights.piece().length());
        if shape.rows == 0
            || shape.rows > MOST_ROWS
            || shape.cols as usize > LONGEST
            || input.len() != shape.cols as usize
            || end > window
        {
            return Err(Wrong::Asked("no such part of the model's weights"));
        }
        let copy = self.given % COPIES;
        if self.vectors.is_empty() {
            let all = COPIES * LONGEST;
            let reserved = self.vectors.try_reserve_exact(all);
            reserved.map_err(|_| Wrong::Asked(NONE))?;
            self.vectors.resize(all, 0);
        }
        // All of the place, with zeros behind the vector: then a look at all
        // memory knows what must be there.
        let start = (VECTORS + copy) * VECTOR_BYTES;
        let known = self.vectors[copy * LONGEST..][..LONGEST].iter_mut();
        let bits = input.iter().map(|x| x.to_bits());
        let bits = bits.chain(core::iter::repeat(0));
        for ((at, known), bits) in (start..).step_by(4).zip(known).zip(bits) {
            *known = bits;
            self.inputs.put(at, bits).ok_or(NO_PLACE)?;
        }
        clean(self.inputs.part(start, VECTOR_BYTES).ok_or(NO_PLACE)?);
        self.copies[copy] = Some(Copied::Given);
        self.given += 1;

        let place = self.begun % PLACES;
        self.cover(place)?;
        for row in 0..shape.rows as usize {
            let bits = self.unwritten(place, row);
            let put = self.results.put(result_of(place) + row * 4, bits);
            put.ok_or(NO_PLACE)?;
        }
        let task = Task {
            from: Source::Model(from, shape),
            vector: 0,
            copy: Some(copy),
        };
        self.launch(task, place, VECTORS + copy, vector, channel, clean)
    }

    /// What is where a result of a model's product comes, before the launch.
    fn unwritten(&self, place: usize, row: usize) -> u32 {
        let long = self
            .contents
            .long(What::Bands, result_of(place) + row / 2 * 8);
        let word = (long >> (row % 2 * 32)) as u32;
        word & regs::UNWRITTEN_BITS | regs::UNWRITTEN_BASE
    }

    /// The first results at a place, for the model. All rows must have one, and
    /// each must be a number. Clean and invalidate before.
    pub fn given(&self, place: usize, output: &mut [f32]) -> Result<(), Wrong> {
        let (_, shape) = self.task(place)?;
        let rows = shape.rows as usize;
        if output.len() > rows {
            return Err(Wrong::Asked("more results than rows"));
        }
        let (mut missing, mut first, mut no_number) = (0, 0, None);
        for row in 0..rows {
            let found = self.found(place, row);
            if found == self.unwritten(place, row) {
                first = if missing == 0 { row } else { first };
                missing += 1;
            } else if !f32::from_bits(found).is_finite() {
                no_number = no_number.or(Some((row, found)));
            }
            if let Some(result) = output.get_mut(row) {
                *result = f32::from_bits(found);
            }
        }
        match no_number {
            _ if missing == rows => Err(Wrong::Nothing),
            _ if missing > 0 => Err(Wrong::Unwritten([missing, rows, first])),
            Some((row, found)) => Err(Wrong::NoNumber(row, found)),
            None => Ok(()),
        }
    }

    /// The same once more, after the chip had more time.
    pub fn given_again(&self, place: usize, mut clean: impl FnMut(Ours)) -> Result<(), Wrong> {
        let part = self.results.part(place * PLACE_BYTES, PLACE_BYTES);
        clean(part.ok_or(NO_PLACE)?);
        self.given(place, &mut [])
    }

    /// For the report: the last launch, if it was one for a model. The first byte
    /// of its weights in the copy, its shape, and the place of its vector.
    pub fn last_given(&self) -> Option<(usize, Shape, usize)> {
        let place = self.begun.checked_sub(1)? % PLACES;
        match self.places[place]? {
            Task {
                from: Source::Model(at, shape),
                copy: Some(copy),
                ..
            } => Some((at, shape, copy)),
            _ => None,
        }
    }

    /// Everything of a launch but its numbers, which are there.
    fn launch(
        &mut self,
        task: Task,
        place: usize,
        input: usize,
        vector: &mut Vector,
        channel: &mut CheckedChannel,
        mut clean: impl FnMut(Ours),
    ) -> Result<Ready, Wrong> {
        let shape = self.shape_of(task.from);
        let start = result_of(place);
        let part = self.results.part(place * PLACE_BYTES, PLACE_BYTES);
        clean(part.ok_or(NO_PLACE)?);
        self.places[place] = Some(task);
        self.begun += 1;

        let input = VECTOR_BYTES * input;
        let weights = match task.from {
            Source::Region(_) => regs::WEIGHTS_PLACE,
            Source::Tile(tile) => regs::WINDOW_PLACE + (tile * shape.weight_bytes()) as u64,
            Source::Model(at, _) => regs::WINDOW_PLACE + at as u64,
        };
        let arguments = [
            Argument::Input {
                place: weights,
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
        let window = self.window.as_ref().map(|filled| filled.weights.piece());
        let data = [
            &self.weights,
            &self.inputs,
            &self.results,
            window.unwrap_or(&self.weights),
        ];
        let around = channel.around(&data[..3 + usize::from(window.is_some())]);
        let launch = vector.prepare_other(PRODUCT, shape.grid(), &arguments, around, clean)?;
        Ok(Ready { launch, place })
    }

    fn found(&self, place: usize, row: usize) -> u32 {
        let word = self.results.view().word(result_of(place) + row * 4);
        word.unwrap_or(0)
    }

    fn task(&self, place: usize) -> Result<(Task, Shape), Wrong> {
        let task = self.places.get(place).copied().flatten().ok_or(NO_PLACE)?;
        Ok((task, self.shape_of(task.from)))
    }

    /// Compare all results at a place. Clean and invalidate before.
    pub fn compare(&self, place: usize) -> Result<Bits, Wrong> {
        let (task, shape) = self.task(place)?;
        let limit = limit(shape.cols);
        let rows = shape.rows as usize;
        let (mut bits, mut wrong) = (Bits::default(), None);
        let (mut count, mut untouched) = (0, 0);
        for row in 0..rows {
            let answer = self.answer(task.from, task.vector, row).ok_or(NO_PLACE)?;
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
            _ if untouched == rows => Err(Wrong::Nothing),
            Some((row, found, wanted)) => Err(Wrong::Rows([count, rows, row], found, wanted)),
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
        let rows = shape.rows as usize;
        let is_right = |row: usize, vector: usize| {
            let answer = self.answer(task.from, vector, row);
            answer.is_some_and(|answer| answer.accepts(self.found(place, row), limit))
        };
        let wrong = |row: &usize| !is_right(*row, task.vector);
        let row = (0..rows).find(wrong)?;
        let answer = *self.answer(task.from, task.vector, row)?;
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
            count: (0..rows).filter(wrong).count(),
            blocks: (0..rows / THREADS as usize).filter(of_block).count(),
            fits: (0..VECTORS)
                .filter(|vector| *vector != task.vector)
                .find(|vector| (0..rows).all(|row| is_right(row, *vector))),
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
                start..start + self.shape_of(task.from).result_bytes()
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
        let end = (VECTORS + COPIES) * VECTOR_BYTES;
        for (at, number) in numbers {
            if view.word(at) != Some(number.to_bits()) {
                return Err(Wrong::Changed("the vectors", at));
            }
        }
        for (copy, vector) in self.copies.iter().enumerate() {
            let start = (VECTORS + copy) * VECTOR_BYTES;
            let part = start..start + VECTOR_BYTES;
            let change = match vector {
                None => self.contents.difference(&view, What::Bands, part),
                Some(Copied::Given) => {
                    let known = self.vectors.get(copy * LONGEST..).unwrap_or_default();
                    let mut both = part.step_by(4).zip(known);
                    both.find(|(at, bits)| view.word(*at) != Some(**bits))
                        .map(|(at, _)| at)
                }
                Some(Copied::Own(vector)) => {
                    let numbers = self.own.get(vector * LONGEST..).unwrap_or_default();
                    let mut both = part.step_by(4).zip(numbers);
                    both.find(|(at, number)| view.word(*at) != Some(number.to_bits()))
                        .map(|(at, _)| at)
                }
            };
            if let Some(at) = change {
                return Err(Wrong::Changed("the vectors", at));
            }
        }
        let rest = end..view.length();
        if let Some(at) = self.contents.difference(&view, What::Bands, rest) {
            return Err(Wrong::Changed("the vectors", at));
        }
        clean(self.results.memory());
        (0..PLACES).try_for_each(|place| self.beside(place))
    }

    /// For the report: the place of the last result for the GPU, its first four
    /// words, and what they are on the CPU. `None` for these: the CPU already
    /// works for the next tile, which it does only after this one was right.
    pub fn last(&self, mut clean: impl FnMut(Ours)) -> Option<Last> {
        let place = self.begun.checked_sub(1)? % PLACES;
        let (task, _) = self.task(place).ok()?;
        clean(self.results.part(place * PLACE_BYTES, PLACE_BYTES)?);
        let words = [0, 1, 2, 3].map(|row| self.found(place, row));
        let answer = |row| {
            let answer = self.answer(task.from, task.vector, row)?;
            Some(answer.result.to_bits())
        };
        let wanted = match [0, 1, 2, 3].map(answer) {
            [Some(a), Some(b), Some(c), Some(d)] => Some([a, b, c, d]),
            _ => None,
        };
        let start = regs::PRODUCTS_PLACE + result_of(place) as u64;
        Some((start, words, wanted))
    }
}
