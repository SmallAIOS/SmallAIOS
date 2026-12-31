// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Weights in the order of the GPU kernel `mv_panel`, and the CPU's stand-in
//! for that kernel (OpenSpec `orin-ga10b-compute-v1`, design decision 26).
//!
//! **The order.** A panel is 32 rows. Four BF16 of one row, for columns c to
//! c + 3, are eight bytes; the eight bytes of the 32 rows follow each other,
//! then come the next four columns. So the 32 threads of a warp read 256 bytes
//! in a row. A matrix has a multiple of 128 rows, the threads of a block; what
//! is missing is filled with rows of zeros, whose results nobody looks at.
//!
//! **One copy** has all matrices of a model, one behind the other:
//! [`PanelLayout`]. [`PanelLayout::fill`] writes it word after word, and
//! [`PanelLayout::check`] finds each weight by row and column, by a statement
//! of its own. Neither uses the other's arithmetic.
//!
//! **One launch** multiplies at most [`MOST_ROWS`] rows with one vector.
//! [`PanelProducts`] cuts products into launches, for whatever [`Launch`]es
//! them: [`HostKernel`] here, the GPU on the board.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use core::fmt;
use core::ops::Range;

use super::cpu_decoder::fill_in_parallel;
use super::products::MatrixProduct;
use super::{TensorView, WeightSource};
use crate::llm::generation::DecoderError;
use crate::tensor::DataType;

/// Rows of a panel: the threads of a warp.
const PANEL: usize = 32;
/// Threads of a block, each with a row of its own.
const BLOCK: usize = 128;
/// The most rows of one launch: a sixteenth of Granite 350M's output head,
/// the largest that step 9 runs.
pub const MOST_ROWS: usize = 6272;

const _: () = assert!(BLOCK.is_multiple_of(PANEL) && MOST_ROWS.is_multiple_of(BLOCK));

/// A BF16 is the upper half of an `f32`.
#[inline(always)]
pub(super) fn bf16(bytes: [u8; 2]) -> f32 {
    f32::from_bits(u32::from(u16::from_le_bytes(bytes)) << 16)
}

/// `w * x + sum`, rounded once, for a `w` that was a BF16. The GPU's `fma`, on
/// any CPU and without a library.
///
/// The product has 32 bits and is exact in `f64`. The sum there may round, and
/// rounding it again to `f32` could go the wrong way. So if it did round, its
/// last bit is made odd: then it is never halfway between two `f32`, and the
/// second rounding goes where a single one would.
#[inline(always)]
pub(super) fn fused(w: f32, x: f32, sum: f32) -> f32 {
    let (a, b) = (f64::from(w) * f64::from(x), f64::from(sum));
    let s = a + b;
    // What the addition lost, exactly (Knuth).
    let of_b = s - a;
    let lost = (a - (s - of_b)) + (b - of_b);
    let bits = s.to_bits();
    // Infinities lose what is not a number, and stay as they are.
    let rounded = lost != 0.0 && !lost.is_nan();
    let odd = if !rounded || bits & 1 == 1 {
        bits
    } else if (lost > 0.0) == (s > 0.0) {
        bits + 1
    } else {
        bits - 1
    };
    f64::from_bits(odd) as f32
}

/// Why there is no copy of the weights to work with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelError {
    /// The kernel cannot multiply this matrix, or it is not there.
    Unfit(String),
    /// The memory for the copy has another size than the layout.
    Size { bytes: usize, needed: usize },
    /// The first weight that is not at its place. A row behind the matrix's
    /// last is one of those that must be zero.
    Misplaced {
        name: String,
        row: usize,
        column: usize,
        found: u16,
        wanted: u16,
    },
    /// The caller ended it.
    Cancelled,
}

impl fmt::Display for PanelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unfit(name) => write!(f, "{name} is not a BF16 matrix that fits the kernel"),
            Self::Size { bytes, needed } => {
                write!(f, "{bytes} bytes for the weights instead of {needed}")
            }
            Self::Misplaced {
                name,
                row,
                column,
                found,
                wanted,
            } => write!(
                f,
                "{name}, row {row}, column {column}: {found:#06x} instead of {wanted:#06x}"
            ),
            Self::Cancelled => f.write_str("arranging the weights was cancelled"),
        }
    }
}

/// One matrix in the copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Placed {
    /// Its first byte in the copy.
    at: usize,
    /// As in the model, without rows of zeros.
    rows: usize,
    cols: usize,
}

impl Placed {
    fn all_rows(&self) -> usize {
        self.rows.next_multiple_of(BLOCK)
    }

    fn bytes(&self) -> usize {
        self.all_rows() * self.cols * 2
    }

    /// Its weights in the model, if they are still of this size.
    fn weights<'a>(
        &self,
        name: &str,
        source: &'a dyn WeightSource,
    ) -> Result<&'a [u8], PanelError> {
        source
            .tensor_view(name)
            .filter(|view| {
                view.dtype == DataType::BFloat16
                    && view.shape == [self.rows as i64, self.cols as i64]
                    && view.data.len() == self.rows * self.cols * 2
            })
            .map(|view| view.data)
            .ok_or_else(|| PanelError::Unfit(name.to_string()))
    }
}

/// One launch of the kernel, with one vector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Launch {
    /// The first byte of its weights in the copy, at a multiple of 256.
    pub at: usize,
    /// Rows, a multiple of 128. Those behind the caller's results are zeros.
    pub rows: usize,
    /// Columns, a multiple of 4.
    pub cols: usize,
}

impl Launch {
    /// The bytes of its weights in the copy.
    pub fn weights(&self) -> Range<usize> {
        self.at..self.at + self.rows * self.cols * 2
    }
}

/// Where each matrix of a model is in the one copy for the GPU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PanelLayout {
    matrices: BTreeMap<String, Placed>,
    bytes: usize,
}

impl PanelLayout {
    /// Give each of these weights a place.
    pub fn new<'a>(
        names: impl Iterator<Item = &'a str>,
        source: &dyn WeightSource,
    ) -> Result<Self, PanelError> {
        let mut layout = Self {
            matrices: BTreeMap::new(),
            bytes: 0,
        };
        for name in names {
            if layout.matrices.contains_key(name) {
                continue;
            }
            let unfit = || PanelError::Unfit(name.to_string());
            let view = source.tensor_view(name).ok_or_else(unfit)?;
            let &[rows, cols] = view.shape else {
                return Err(unfit());
            };
            let size = |n| usize::try_from(n).ok().filter(|&n| n > 0);
            let (rows, cols) = size(rows).zip(size(cols)).ok_or_else(unfit)?;
            let bytes = rows.checked_mul(cols).and_then(|n| n.checked_mul(2));
            if view.dtype != DataType::BFloat16
                || !cols.is_multiple_of(4)
                || bytes != Some(view.data.len())
            {
                return Err(unfit());
            }
            let placed = Placed {
                at: layout.bytes,
                rows,
                cols,
            };
            layout.bytes += placed.bytes();
            layout.matrices.insert(name.to_string(), placed);
        }
        Ok(layout)
    }

    /// Bytes of the copy.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// How many matrices it has.
    pub fn matrices(&self) -> usize {
        self.matrices.len()
    }

    /// The launches that multiply one matrix with one vector.
    pub fn launches(&self, name: &str) -> Option<impl Iterator<Item = Launch> + use<>> {
        let placed = *self.matrices.get(name)?;
        let rows = placed.all_rows();
        Some((0..rows).step_by(MOST_ROWS).map(move |first| Launch {
            at: placed.at + first * placed.cols * 2,
            rows: MOST_ROWS.min(rows - first),
            cols: placed.cols,
        }))
    }

    fn check_size(&self, bytes: usize) -> Result<(), PanelError> {
        if bytes != self.bytes {
            let needed = self.bytes;
            return Err(PanelError::Size { bytes, needed });
        }
        Ok(())
    }

    /// Write the copy, each matrix from front to back. Asks `go_on` after each panel, that
    /// is every 64 KiB for 1024 columns, and ends when it says no.
    pub fn fill(
        &self,
        source: &dyn WeightSource,
        copy: &mut [u8],
        go_on: &mut dyn FnMut() -> bool,
    ) -> Result<(), PanelError> {
        self.check_size(copy.len())?;
        for (name, placed) in &self.matrices {
            let weights = placed.weights(name, source)?;
            let mine = &mut copy[placed.at..][..placed.bytes()];
            let row_bytes = placed.cols * 2;
            for (number, panel) in mine.chunks_exact_mut(PANEL * row_bytes).enumerate() {
                let rows = weights.chunks_exact(row_bytes).skip(number * PANEL);
                let mut rows = rows.take(PANEL);
                for lane in 0..PANEL {
                    let row = rows.next();
                    let words = panel[lane * 8..].chunks_mut(PANEL * 8);
                    match row {
                        Some(row) => {
                            for (word, four) in words.zip(row.chunks_exact(8)) {
                                word[..8].copy_from_slice(four);
                            }
                        }
                        None => words.for_each(|word| word[..8].fill(0)),
                    }
                }
                if !go_on() {
                    return Err(PanelError::Cancelled);
                }
            }
        }
        Ok(())
    }

    /// Whether every weight of the model is where the kernel will look for it,
    /// and the rows of zeros are zeros. Only for a copy that is complete:
    /// then it also finds matrices that lie over each other.
    ///
    /// The second statement of the layout. It goes by row and column, in plain
    /// numbers, and shares nothing with [`Self::fill`] but where a matrix
    /// begins. Asks `go_on` every 32 rows.
    pub fn check(
        &self,
        source: &dyn WeightSource,
        copy: &[u8],
        go_on: &mut dyn FnMut() -> bool,
    ) -> Result<(), PanelError> {
        self.check_size(copy.len())?;
        for (name, placed) in &self.matrices {
            let weights = placed.weights(name, source)?;
            let Placed { at, rows, cols } = *placed;
            for row in 0..rows.div_ceil(128) * 128 {
                for column in 0..cols {
                    let place = at
                        + row / 32 * (64 * cols)
                        + column / 4 * 256
                        + row % 32 * 8
                        + column % 4 * 2;
                    let found = u16::from_le_bytes([copy[place], copy[place + 1]]);
                    let wanted = if row < rows {
                        let from = (row * cols + column) * 2;
                        u16::from_le_bytes([weights[from], weights[from + 1]])
                    } else {
                        0
                    };
                    if found != wanted {
                        return Err(PanelError::Misplaced {
                            name: name.to_string(),
                            row,
                            column,
                            found,
                            wanted,
                        });
                    }
                }
                if row % 32 == 31 && !go_on() {
                    return Err(PanelError::Cancelled);
                }
            }
        }
        Ok(())
    }
}

/// Runs the kernel once: on a GPU, or something that stands for it.
pub trait Launcher {
    /// Multiply the weights of `launch` with `input`, one vector, and give the
    /// first `output.len()` results. Whoever does this on a GPU asks the work
    /// gate before each launch.
    fn launch(
        &mut self,
        launch: Launch,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<(), DecoderError>;

    /// As [`MatrixProduct::between`].
    fn between(&mut self) -> Result<(), DecoderError> {
        Ok(())
    }
}

/// Works out a decoder's products in launches of `mv_panel`.
pub struct PanelProducts<'a, L> {
    layout: &'a PanelLayout,
    launcher: L,
    /// Products with one vector that came back without an error, and the launches
    /// that they took.
    pub products: usize,
    pub launches: usize,
    /// Bytes of weights that they read.
    pub read: u64,
}

impl<'a, L: Launcher> PanelProducts<'a, L> {
    pub const fn new(layout: &'a PanelLayout, launcher: L) -> Self {
        Self {
            layout,
            launcher,
            products: 0,
            launches: 0,
            read: 0,
        }
    }
}

impl<L: Launcher> MatrixProduct for PanelProducts<'_, L> {
    fn multiply(
        &mut self,
        name: &str,
        weight: &TensorView<'_>,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<(), DecoderError> {
        let placed = self.layout.matrices.get(name);
        let placed = placed
            .filter(|p| weight.shape == [p.rows as i64, p.cols as i64])
            .ok_or_else(|| DecoderError::Backend(format!("{name} is not among the weights")))?;
        let vectors = input.chunks_exact(placed.cols);
        for (input, results) in vectors.zip(output.chunks_exact_mut(placed.rows)) {
            let launches = self.layout.launches(name).into_iter().flatten();
            for (launch, results) in launches.zip(results.chunks_mut(MOST_ROWS)) {
                self.launcher.launch(launch, input, results)?;
                self.launches += 1;
                self.read += launch.weights().len() as u64;
            }
            self.products += 1;
        }
        Ok(())
    }

    fn between(&mut self) -> Result<(), DecoderError> {
        self.launcher.between()
    }
}

/// `mv_panel` on the CPU: the same words in the same order with the same
/// roundings, so every bit is what the GPU has to give.
pub struct HostKernel<'a> {
    copy: &'a [u8],
    threads: usize,
}

impl<'a> HostKernel<'a> {
    /// `copy` is what [`PanelLayout::fill`] made. `threads` counts only where
    /// there is an operating system.
    pub const fn new(copy: &'a [u8], threads: usize) -> Self {
        Self { copy, threads }
    }
}

/// One thread of the kernel, line by line as in `gpu-kernels/src/lib.rs`.
fn mv_panel(w: &[[u8; 8]], x: &[f32], cols: usize, row: usize) -> f32 {
    let panel = row / 32 * (cols / 4) * 32;
    let w = w[panel + row % 32..].iter().step_by(32);
    let [mut a, mut b, mut c, mut d] = [0f32; 4];
    for (four, [x0, x1, x2, x3]) in w.zip(x.as_chunks().0) {
        let [w0, w1, w2, w3, w4, w5, w6, w7] = *four;
        a = fused(bf16([w0, w1]), *x0, a);
        b = fused(bf16([w2, w3]), *x1, b);
        c = fused(bf16([w4, w5]), *x2, c);
        d = fused(bf16([w6, w7]), *x3, d);
    }
    (a + b) + (c + d)
}

impl Launcher for HostKernel<'_> {
    fn launch(
        &mut self,
        launch: Launch,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<(), DecoderError> {
        let w = self.copy.get(launch.weights());
        let w = w.ok_or_else(|| DecoderError::Backend("weights outside the copy".to_string()))?;
        let w = w.as_chunks().0;
        let rows = output.len();
        let workers = self.threads.clamp(1, rows.max(1));
        fill_in_parallel(output, 1, rows, workers, &|first, _, part| {
            for (row, y) in (first..).zip(part) {
                *y = mv_panel(w, input, launch.cols, row);
            }
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_loader::products::Checked;
    use alloc::vec;
    use alloc::vec::Vec;

    /// Different bits, without a library.
    fn random(seed: u64) -> impl FnMut() -> u64 {
        let mut state = seed;
        move || {
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let z = (state ^ state >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            let z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ z >> 31
        }
    }

    /// Matrices by name.
    struct Model(Vec<(&'static str, [i64; 2], Vec<u8>)>);

    impl WeightSource for Model {
        fn tensor_view<'a>(&'a self, name: &str) -> Option<TensorView<'a>> {
            let (_, shape, data) = self.0.iter().find(|(n, ..)| *n == name)?;
            Some(TensorView {
                dtype: DataType::BFloat16,
                shape,
                data,
            })
        }
    }

    impl Model {
        fn layout(&self) -> PanelLayout {
            PanelLayout::new(self.0.iter().map(|(n, ..)| *n), self).unwrap()
        }
        fn filled(&self) -> (PanelLayout, Vec<u8>) {
            let layout = self.layout();
            // Nothing that was there before may stay.
            let mut copy = vec![0xa5; layout.bytes()];
            layout.fill(self, &mut copy, &mut || true).unwrap();
            (layout, copy)
        }
    }

    /// Every weight has a number of its own, never 0.
    fn numbered() -> Model {
        let mut next = 0u16;
        let shapes = [("b", [256, 8]), ("a", [40, 4]), ("c", [128, 36])];
        Model(
            shapes
                .map(|(name, [rows, cols])| {
                    let data = (0..rows * cols).flat_map(|_| {
                        next += 1;
                        next.to_le_bytes()
                    });
                    (name, [rows, cols], data.collect())
                })
                .into(),
        )
    }

    /// Weights and vectors of usual sizes.
    fn usual(rows: usize, cols: usize, vectors: usize) -> (Model, Vec<f32>) {
        let mut random = random(rows as u64);
        let mut number = |exponents: u64| {
            let bits = random();
            let exponent = 127 - bits % exponents;
            f32::from_bits((bits >> 32) as u32 & 0x807f_ffff | (exponent as u32) << 23)
        };
        let weights = (0..rows * cols).flat_map(|_| {
            let [_, _, low, high] = number(12).to_le_bytes();
            [low, high]
        });
        let model = Model(vec![("w", [rows as i64, cols as i64], weights.collect())]);
        (model, (0..cols * vectors).map(|_| number(20)).collect())
    }

    #[test]
    fn fused_rounds_once() {
        let mut random = random(1);
        let same = |w: f32, x: f32, sum: f32| {
            let w = bf16([w.to_le_bytes()[2], w.to_le_bytes()[3]]);
            let (got, want) = (fused(w, x, sum), w.mul_add(x, sum));
            assert!(
                got.to_bits() == want.to_bits() || got.is_nan() && want.is_nan(),
                "{w:e} * {x:e} + {sum:e}: {got:e}, not {want:e}"
            );
            // Twice rounded: what this function must not be.
            (f64::from(w) * f64::from(x) + f64::from(sum)) as f32 != want && !want.is_nan()
        };
        let mut hard = 0;
        for _ in 0..if cfg!(miri) { 500 } else { 2_000_000 } {
            let (a, b) = (random(), random());
            let any = |bits: u64| f32::from_bits(bits as u32);
            same(any(a), any(a >> 32), any(b));
            // Close to each other, so that the last bits matter.
            let near = |bits: u64, most: u32| {
                any(bits & 0x807f_ffff | u64::from(127 - (bits >> 24) as u32 % 64 % most) << 23)
            };
            let (w, x) = (near(a, 4), near(a >> 32, 4));
            same(w, x, near(b, 40));
        }
        // An odd multiple of half a unit of the sum, and 1 to 3 parts of up to
        // 2^31 more or less: `f64` loses those and sees a tie.
        for n in 129..=255u64 {
            for odd in [1, 3, 5, 7u64] {
                for half in [1 << 29, 1 << 30, 1u64 << 31] {
                    let m = (odd * half + n / 2) / n;
                    if !(1 << 23..1 << 24).contains(&m) || n * m == odd * half {
                        continue;
                    }
                    for last in [0, 1, 2, 3] {
                        let sum = ((1 << 23) + last) as f32 * (2 * half) as f32;
                        for (n, sum) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)]
                            .map(|(a, b)| (n as f32 * a, sum * b))
                        {
                            hard += usize::from(same(n, m as f32, sum));
                        }
                    }
                }
            }
        }
        // They do reach the cases that this is about.
        assert!(hard > 10, "{hard}");
        let ends = [
            0.0,
            -0.0,
            1.0,
            f32::MAX,
            f32::MIN,
            f32::MIN_POSITIVE,
            f32::from_bits(1),
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NAN,
        ];
        for w in ends {
            for x in ends {
                for sum in ends {
                    same(w, x, sum);
                }
            }
        }
    }

    #[test]
    fn weights_go_where_the_design_says() {
        let model = numbered();
        let (layout, copy) = model.filled();
        // Rows of zeros make 128 of 40. The order is that of the names given.
        assert_eq!(layout.bytes(), 256 * 8 * 2 + 128 * 4 * 2 + 128 * 36 * 2);
        assert_eq!(layout.matrices(), 3);
        let at = |byte: usize| u16::from_le_bytes([copy[byte], copy[byte + 1]]);
        // "b": row 0, columns 0 to 3; row 1; row 0, column 4; row 33, column 6.
        assert_eq!([0, 2, 4, 6].map(at), [1, 2, 3, 4]);
        assert_eq!(at(8), 9);
        assert_eq!(at(256), 5);
        assert_eq!(at(512 + 256 + 8 + 4), 33 * 8 + 7);
        // "a", behind it: row 39, column 3 is its last. Then zeros.
        let a = 4096;
        assert_eq!(at(a + 256 + 7 * 8 + 6), 2048 + 160);
        assert!((a + 256 + 64..a + 1024)
            .step_by(2)
            .all(|byte| at(byte) == 0));
    }

    /// All weights by row and column, rows of zeros included; the first is
    /// the one that a wrong byte is found at.
    #[test]
    fn a_wrong_byte_anywhere_is_found_at_its_row_and_column() {
        let model = numbered();
        let (layout, mut copy) = model.filled();
        layout.check(&model, &copy, &mut || true).unwrap();
        let step = if cfg!(miri) { 997 } else { 1 };
        for byte in (0..copy.len()).step_by(step) {
            copy[byte] ^= 0x10;
            let error = layout.check(&model, &copy, &mut || true).unwrap_err();
            copy[byte] ^= 0x10;
            let PanelError::Misplaced {
                name,
                row,
                column,
                found,
                wanted,
            } = error
            else {
                panic!("{error}");
            };
            let (_, [rows, cols], data) = model.0.iter().find(|(n, ..)| *n == name).unwrap();
            let from = (row * *cols as usize + column) * 2;
            let stored = data
                .get(from..from + 2)
                .map_or(0, |b| b[0] as u16 | (b[1] as u16) << 8);
            assert_eq!(wanted, stored, "{byte}");
            assert_eq!(row >= *rows as usize, wanted == 0, "{byte}");
            let changed = [found, wanted].map(u16::to_le_bytes);
            assert_eq!(changed[0][byte % 2] ^ changed[1][byte % 2], 0x10);
        }
    }

    #[test]
    fn other_orders_are_refused() {
        let model = numbered();
        let (layout, copy) = model.filled();
        let check = |copy: &[u8]| layout.check(&model, copy, &mut || true);
        // As in the file.
        let plain: Vec<u8> = model
            .0
            .iter()
            .flat_map(|(.., data)| data)
            .copied()
            .collect();
        let mut wrong = plain.clone();
        wrong.resize(copy.len(), 0);
        assert!(matches!(check(&wrong), Err(PanelError::Misplaced { .. })));
        // Two words, two panels and two matrices in each other's place.
        for (length, other) in [(8, 8), (8, 256), (512, 512), (1024, 4096)] {
            let mut wrong = copy.clone();
            for byte in 0..length {
                wrong.swap(byte, other + byte);
            }
            assert!(check(&wrong).is_err(), "{length} {other}");
        }
        for bytes in [0, copy.len() - 2] {
            let size = PanelError::Size {
                bytes,
                needed: copy.len(),
            };
            assert_eq!(check(&copy[..bytes]), Err(size.clone()));
            let mut memory = vec![0; bytes];
            assert_eq!(layout.fill(&model, &mut memory, &mut || true), Err(size));
        }
        // Another model than the one it was made for.
        let mut other = numbered();
        other.0[1].1 = [20, 8];
        assert_eq!(
            layout.check(&other, &copy, &mut || true),
            Err(PanelError::Unfit("a".into()))
        );
    }

    #[test]
    fn matrices_that_do_not_fit_the_kernel_get_no_place() {
        let mut model = Model(vec![("w", [128, 6], vec![0; 128 * 6 * 2])]);
        let unfit = Err(PanelError::Unfit("w".into()));
        assert_eq!(PanelLayout::new(["w"].into_iter(), &model), unfit);
        for (shape, bytes) in [
            ([128, 8], 128 * 8),
            ([0, 8], 0),
            ([-1, 8], 16),
            ([i64::MAX, 8], 16),
        ] {
            model.0[0] = ("w", shape, vec![0; bytes]);
            assert_eq!(PanelLayout::new(["w"].into_iter(), &model), unfit);
        }
        assert_eq!(
            PanelLayout::new(["v"].into_iter(), &model),
            Err(PanelError::Unfit("v".into()))
        );
        struct Floats([u8; 4 * 4]);
        impl WeightSource for Floats {
            fn tensor_view<'a>(&'a self, _: &str) -> Option<TensorView<'a>> {
                Some(TensorView {
                    dtype: DataType::Float,
                    shape: &[1, 4],
                    data: &self.0,
                })
            }
        }
        assert_eq!(PanelLayout::new(["w"].into_iter(), &Floats([0; 16])), unfit);
    }

    #[test]
    fn both_ask_after_each_panel_and_stop() {
        let model = numbered();
        let layout = model.layout();
        let mut copy = vec![0; layout.bytes()];
        // 256, 128 and 128 rows.
        let panels = 8 + 4 + 4;
        for last in 1..=panels + 1 {
            for fill in [true, false] {
                let mut calls = 0;
                let mut go_on = || {
                    calls += 1;
                    calls != last
                };
                let result = if fill {
                    layout.fill(&model, &mut copy, &mut go_on)
                } else {
                    let (_, copy) = model.filled();
                    layout.check(&model, &copy, &mut go_on)
                };
                if last > panels {
                    assert_eq!((result, calls), (Ok(()), panels));
                } else {
                    assert_eq!((result, calls), (Err(PanelError::Cancelled), last));
                }
            }
        }
    }

    #[test]
    fn launches_cover_each_row_once() {
        let rows = [1, 128, 129, 6272, 6273, 100_352];
        for rows in rows {
            let model = Model(vec![
                ("first", [128, 4], vec![0; 1024]),
                ("w", [rows, 4], vec![0; rows as usize * 8]),
            ]);
            let layout = model.layout();
            let mut at = 1024;
            let mut all = 0;
            for launch in layout.launches("w").unwrap() {
                assert_eq!((launch.at, launch.cols), (at, 4));
                assert!(launch.at.is_multiple_of(256) && launch.rows.is_multiple_of(128));
                assert!((1..=6272).contains(&launch.rows));
                at = launch.weights().end;
                all += launch.rows;
            }
            assert_eq!(at, layout.bytes());
            assert_eq!(all, (rows as usize).next_multiple_of(128));
        }
        assert!(numbered().layout().launches("d").is_none());
    }

    /// Two vectors through several launches, for numbers of threads that cut
    /// panels: near the exact sums, with the bits of the kernel's order.
    #[test]
    fn the_stand_in_multiplies_as_the_kernel_does() {
        for (rows, cols) in [(1, 4), (40, 64), (6272 + 130, 8), (256, 1024)] {
            if cfg!(miri) && rows * cols > 4000 {
                continue;
            }
            let (model, input) = usual(rows, cols, 2);
            let (layout, copy) = model.filled();
            let view = model.tensor_view("w").unwrap();
            let mut first: Option<Vec<f32>> = None;
            for threads in [0, 1, 3, 64] {
                let mut output = vec![f32::NAN; rows * 2];
                let products = PanelProducts::new(&layout, HostKernel::new(&copy, threads));
                let mut checked = Checked::new(products, || Ok(()));
                checked.multiply("w", &view, &input, &mut output).unwrap();
                assert_eq!((checked.count, checked.equal), (2, 2));
                assert!(checked.worst > 0.0 && checked.worst <= 1.0);
                assert_eq!(first.get_or_insert(output.clone()), &output);
            }
        }
    }

    /// Changes one result of the stand-in.
    struct Wrong<'a>(HostKernel<'a>, fn(f32) -> f32);

    impl Launcher for Wrong<'_> {
        fn launch(&mut self, l: Launch, x: &[f32], y: &mut [f32]) -> Result<(), DecoderError> {
            self.0.launch(l, x, y)?;
            y[7] = (self.1)(y[7]);
            Ok(())
        }
    }

    #[test]
    fn a_result_outside_its_bound_is_an_error_and_a_near_one_is_told() {
        let (model, input) = usual(128, 256, 1);
        let (layout, copy) = model.filled();
        let view = model.tensor_view("w").unwrap();
        let run = |change| {
            let kernel = Wrong(HostKernel::new(&copy, 1), change);
            let mut checked = Checked::new(PanelProducts::new(&layout, kernel), || Ok(()));
            let result = checked.multiply("w", &view, &input, &mut [0.0; 128]);
            let first = checked.first_unequal.map(|first| first.row);
            result.map(|()| (checked.equal, checked.unequal_rows, first))
        };
        assert_eq!(run(|y| y), Ok((1, 0, None)));
        assert_eq!(
            run(|y| f32::from_bits(y.to_bits() ^ 1)),
            Ok((0, 1, Some(7)))
        );
        for change in [
            |_| 0.0,
            |_| f32::NAN,
            |_| f32::INFINITY,
            |y: f32| -y,
            |y: f32| y * 1.01,
        ] {
            let error = run(change).unwrap_err();
            assert!(
                matches!(&error, DecoderError::Backend(why) if why.contains("w, row 7")),
                "{error:?}"
            );
        }
    }

    #[test]
    fn a_comparison_can_be_ended() {
        let (model, input) = usual(256, 8, 1);
        let (layout, copy) = model.filled();
        let view = model.tensor_view("w").unwrap();
        for last in 1..=9 {
            let mut calls = 0;
            let result = {
                let kernel = PanelProducts::new(&layout, HostKernel::new(&copy, 1));
                let mut checked = Checked::new(kernel, || {
                    calls += 1;
                    if calls == last {
                        return Err(DecoderError::EmptyPrompt);
                    }
                    Ok(())
                });
                checked.multiply("w", &view, &input, &mut [0.0; 256])
            };
            assert_eq!((result.is_ok(), calls), (last == 9, last.min(8)));
        }
    }

    #[test]
    fn a_matrix_without_a_place_is_refused() {
        let model = numbered();
        let (layout, copy) = model.filled();
        let mut products = PanelProducts::new(&layout, HostKernel::new(&copy, 1));
        let view = model.tensor_view("b").unwrap();
        for name in ["d", "a"] {
            let error = products.multiply(name, &view, &[0.0; 8], &mut [0.0; 256]);
            assert!(matches!(error, Err(DecoderError::Backend(_))), "{name}");
        }
        assert_eq!(products.launches, 0);
        // A copy that is too short.
        let mut products = PanelProducts::new(&layout, HostKernel::new(&copy[..100], 1));
        assert!(products
            .multiply("b", &view, &[0.0; 8], &mut [0.0; 256])
            .is_err());
        assert_eq!(products.launches, 0);
    }
}
