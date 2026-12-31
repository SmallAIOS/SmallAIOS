// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Where the products of activations with a model's weight matrices are
//! worked out.
//!
//! [`CpuDecoderSession`](super::CpuDecoderSession) does it on the CPU.
//! [`CpuDecoderSession::through`](super::CpuDecoderSession::through) hands
//! every one of them to another [`MatrixProduct`]; everything else stays on
//! the CPU. [`Checked`] stands before one and compares it with the weights in
//! the file.

use alloc::format;
use alloc::string::{String, ToString};
use core::fmt;

use super::exact;
use super::TensorView;
use crate::llm::generation::DecoderError;
use crate::tensor::DataType;

/// Works out the products of a decoder with its weight matrices.
pub trait MatrixProduct {
    /// For each vector of `input`, the sum over c of `weight[row][c] * x[c]`
    /// for every row.
    ///
    /// `name` is the weight's name in the model, `weight` the matrix as stored,
    /// `[rows, columns]` in row order. `input` holds whole vectors, one after
    /// the other, and `output` has room for as many results.
    ///
    /// The caller has checked the sizes, and asks the work gate only between
    /// two products: one that takes long has to look after it by itself. An
    /// error ends the answer. Nobody works the product out in another way.
    fn multiply(
        &mut self,
        name: &str,
        weight: &TensorView<'_>,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<(), DecoderError>;

    /// The session calls this before each of its operators, those that it works
    /// out by itself included. For a back end that needs somebody to look after
    /// it every few milliseconds. An error ends the answer.
    fn between(&mut self) -> Result<(), DecoderError> {
        Ok(())
    }
}

pub use smallaios_sched_types::handover::Lane;

/// Other cores that work out parts of one product.
///
/// A part is called with its number and a [`Lane`]: it asks the lane before
/// each of its rows whether to stop, and tells it each row that is written.
/// Parts write straight into the caller's output and allocate nothing.
pub trait Helpers {
    /// For how many cores a product can be cut now, the caller's included.
    /// 1: nobody helps.
    ///
    /// The session asks this once for each product that is large enough to
    /// share, and for no other reason: an implementation may count them.
    fn cores(&self) -> usize;

    /// Call `job` once for each of `parts` parts, 2 up to [`Self::cores`],
    /// part 0 on the caller's core and every other part on a core of its own.
    /// `name` is the weight's name, for messages.
    ///
    /// `Ok(true)`: every part has ended, and nobody uses `job` any more.
    /// `Ok(false)`: no part was called; the caller works the product out
    /// alone. `Err`: the answer ends; parts may be unfinished, and nobody
    /// uses `job` any more. An implementation that cannot say so must not
    /// return.
    fn lend(
        &self,
        name: &str,
        parts: usize,
        job: &(dyn Fn(usize, &Lane<'_>) + Sync),
    ) -> Result<bool, DecoderError>;
}

impl<P: MatrixProduct + ?Sized> MatrixProduct for &mut P {
    fn multiply(
        &mut self,
        name: &str,
        weight: &TensorView<'_>,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<(), DecoderError> {
        (**self).multiply(name, weight, input, output)
    }

    fn between(&mut self) -> Result<(), DecoderError> {
        (**self).between()
    }
}

/// How far a result of `mv_panel` may be from the exact sum: a part of the sum
/// of the absolute products, and a rest for numbers too small to be normal.
///
/// A product goes through at most `cols / 4` fused steps and two additions.
/// Each rounds once: by a part of 2^-24, or by half of the smallest `f32`,
/// 2^-149. The exact sum is worked out in `f64`, whose own additions, no more
/// than `cols` for one product, round by 2^-53 each.
fn limit(cols: usize) -> (f64, f64) {
    let steps = (cols / 4 + 2) as f64;
    let error = steps / 16_777_216.0;
    let own = cols as f64 * (f64::EPSILON / 2.0);
    let smallest = f64::from(f32::from_bits(1));
    (error / (1.0 - error) + own, steps * smallest)
}

/// A result within its bound whose bits are not the CPU's in the kernel's order.
#[derive(Debug, Clone, PartialEq)]
pub struct Unequal {
    /// The weight's name.
    pub name: String,
    pub row: usize,
    /// The other back end's result, and the CPU's.
    pub result: f32,
    pub cpu: f32,
    /// How far the result is from the exact sum, as a part of its bound.
    pub part: f64,
}

impl fmt::Display for Unequal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}, row {}: {:#010x} ({:e}), the CPU has {:#010x} ({:e}), {:.4} of the bound",
            self.name,
            self.row,
            self.result.to_bits(),
            self.result,
            self.cpu.to_bits(),
            self.cpu,
            self.part
        )
    }
}

/// Passes products on and compares each result with the weights as stored in
/// the file, which know nothing of panels. A result outside its bound is an
/// error. Slow: it works every product out twice more. So it calls `between`
/// after every 32 rows, for whoever has to look after something meanwhile, and
/// ends with its error.
///
/// The bound proves only that a result may come from the kernel's roundings.
/// With a model's own activations it is wide enough to hide many a missing
/// weight. The bits are the sharp sign, so where they first differ is kept.
pub struct Checked<P, B> {
    products: P,
    between: B,
    /// Products looked at, one for each vector.
    pub count: usize,
    /// How many of them have the bits that the CPU gets in the kernel's order.
    pub equal: usize,
    /// Results with other bits, in all products.
    pub unequal_rows: usize,
    /// The first of them.
    pub first_unequal: Option<Unequal>,
    /// The largest error, as a part of what its bound allows.
    pub worst: f64,
    /// Whether it has ended because a result was outside its bound.
    pub outside: bool,
}

impl<P: MatrixProduct, B: FnMut() -> Result<(), DecoderError>> Checked<P, B> {
    pub const fn new(products: P, between: B) -> Self {
        Self {
            products,
            between,
            count: 0,
            equal: 0,
            unequal_rows: 0,
            first_unequal: None,
            worst: 0.0,
            outside: false,
        }
    }
}

impl<P: MatrixProduct, B: FnMut() -> Result<(), DecoderError>> MatrixProduct for Checked<P, B> {
    fn multiply(
        &mut self,
        name: &str,
        weight: &TensorView<'_>,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<(), DecoderError> {
        self.products.multiply(name, weight, input, output)?;
        let (DataType::BFloat16, &[rows, cols]) = (weight.dtype, weight.shape) else {
            return Err(DecoderError::Backend(format!("{name} is no BF16 matrix")));
        };
        let (rows, cols) = (rows as usize, cols as usize);
        let (part, rest) = limit(cols);
        for (x, results) in input.chunks_exact(cols).zip(output.chunks_exact(rows)) {
            let unequal_before = self.unequal_rows;
            let weights = weight.data.chunks_exact(cols * 2);
            for (row, (weights, &result)) in weights.zip(results).enumerate() {
                let exact::Row {
                    kernel: same,
                    exact,
                    size,
                } = exact::row(weights, x);
                let off = (f64::from(result) - exact).abs();
                let most = part * size + rest;
                // What is not a number is not near enough, nor is anything
                // to a sum that is not finite.
                if off.is_nan() || off > most || !most.is_finite() {
                    self.outside = true;
                    return Err(DecoderError::Backend(format!(
                        "{name}, row {row}: {result:e} instead of {exact:e}, \
                         may be off by {most:e}"
                    )));
                }
                let part = off / most;
                self.worst = self.worst.max(part);
                if same.to_bits() != result.to_bits() {
                    self.unequal_rows += 1;
                    self.first_unequal.get_or_insert_with(|| Unequal {
                        name: name.to_string(),
                        row,
                        result,
                        cpu: same,
                        part,
                    });
                }
                if row % 32 == 31 {
                    (self.between)()?;
                }
            }
            self.count += 1;
            self.equal += usize::from(self.unequal_rows == unequal_before);
        }
        Ok(())
    }

    fn between(&mut self) -> Result<(), DecoderError> {
        self.products.between()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;

    /// Always has these results.
    struct Fixed(Vec<f32>);

    impl MatrixProduct for Fixed {
        fn multiply(
            &mut self,
            _: &str,
            _: &TensorView<'_>,
            _: &[f32],
            output: &mut [f32],
        ) -> Result<(), DecoderError> {
            output.copy_from_slice(&self.0);
            Ok(())
        }
    }

    type Never = fn() -> Result<(), DecoderError>;

    /// Compares `results` with a matrix whose rows are all `weights`.
    fn compared(
        weights: &[f32],
        x: &[f32],
        results: &[f32],
    ) -> (Result<(), DecoderError>, Checked<Fixed, Never>) {
        let row: Vec<u8> = weights
            .iter()
            .flat_map(|w| {
                let [0, 0, low, high] = w.to_le_bytes() else {
                    panic!("{w:e} is no BF16");
                };
                [low, high]
            })
            .collect();
        let view = TensorView {
            dtype: DataType::BFloat16,
            shape: &[results.len() as i64, weights.len() as i64],
            data: &row.repeat(results.len()),
        };
        let vectors = x.len() / weights.len();
        let mut checked = Checked::new(Fixed(results.repeat(vectors)), (|| Ok(())) as Never);
        let mut output = vec![0.0; results.len() * vectors];
        let result = checked.multiply("w", &view, x, &mut output);
        (result, checked)
    }

    fn is_near(weights: &[f32], x: &[f32], result: f32) -> bool {
        compared(weights, x, &[result]).0.is_ok()
    }

    /// The numbers of design decision 26, worked out elsewhere.
    #[test]
    fn the_bound_is_that_of_the_design() {
        for (cols, part, rest) in [
            (1024, 1.537_823_495_220_762_3e-5, 258u32),
            (2048, 3.063_772_628_342_45e-5, 514),
        ] {
            let (got, got_rest) = limit(cols);
            // So near that also the part for the roundings of `f64` shows,
            // which is 1.1e-13 for 1024 columns.
            assert!((got - part).abs() < 1e-18, "{cols}: {got:e}");
            // As many times 2^-149, exactly.
            assert_eq!(got_rest, f64::from(f32::from_bits(rest)), "{cols}");
        }
    }

    /// The exact sum is 0 and that of the absolute products 1024, so the
    /// results next to the bound are the next `f32` on each side of it.
    #[test]
    fn the_last_result_inside_the_bound_passes_and_the_next_one_does_not() {
        let weights: Vec<f32> = (0..1024).map(|c| [1.0, -1.0][c % 2]).collect();
        let x = [1.0; 1024];
        let bound = 1024.0 * 1.537_823_495_220_762_3e-5f64;
        let near = bound as f32;
        let inside = if f64::from(near) > bound {
            near.next_down()
        } else {
            near
        };
        for sign in [1.0, -1.0] {
            assert!(is_near(&weights, &x, sign * inside));
            assert!(!is_near(&weights, &x, sign * inside.next_up()));
        }
    }

    /// Products too small to be normal: there a rounding is no part of the
    /// sum, but up to half of 2^-149, three times for 4 columns.
    #[test]
    fn results_that_are_not_normal_have_room_for_their_roundings() {
        let weights = [f32::MIN_POSITIVE; 4];
        // The exact sum is 0, and then 2^-139, which is 1024 times 2^-149.
        for (x, exact) in [([0.0; 4], 0), ([2f32.powi(-15); 4], 1024)] {
            assert!(is_near(&weights, &x, f32::from_bits(exact)));
            assert!(is_near(&weights, &x, f32::from_bits(exact + 3)));
            assert!(!is_near(&weights, &x, f32::from_bits(exact + 4)));
        }
        // Each product is 2^-150, half of the smallest number, and rounds to
        // 0. The exact sum is twice the smallest: a right product, which the
        // part of the sum alone would refuse.
        let x = [2f32.powi(-24); 4];
        let (result, checked) = compared(&weights, &x, &[0.0]);
        assert_eq!((result, checked.equal), (Ok(()), 1));
    }

    #[test]
    fn the_first_result_with_other_bits_is_kept() {
        let (weights, x) = ([1.0, 2.0, 3.0, 4.0], [1.0; 4]);
        let off = 10f32.next_up();
        let (result, checked) = compared(&weights, &x, &[10.0; 3]);
        assert_eq!(result, Ok(()));
        assert_eq!((checked.equal, checked.unequal_rows), (1, 0));
        assert_eq!(checked.first_unequal, None);

        // Two vectors: two products, each with two such rows.
        let (result, checked) =
            compared(&weights, &[1.0; 8], &[10.0, off, 10.0, 10f32.next_down()]);
        assert_eq!(result, Ok(()));
        assert_eq!((checked.count, checked.equal), (2, 0));
        assert_eq!(checked.unequal_rows, 4);
        let first = checked.first_unequal.unwrap();
        // 2^-20 of a bound of 3 parts of 2^-24 of 10.
        assert_eq!(
            alloc::format!("{first}"),
            "w, row 1: 0x41200001 (1.0000001e1), the CPU has 0x41200000 (1e1), \
             0.5333 of the bound"
        );

        // It is still there when a later result ends the comparison.
        let (result, checked) = compared(&weights, &x, &[off, 11.0]);
        assert!(result.is_err());
        assert_eq!(checked.first_unequal.unwrap().row, 0);
    }
}
