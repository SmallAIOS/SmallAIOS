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

use super::panels::{bf16, fused};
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
}

/// How far a result of `mv_panel` may be from the exact sum: a part of the sum
/// of the absolute products, and a rest for numbers too small to be normal.
///
/// A product goes through at most `cols / 4` fused steps and two additions.
/// Each rounds once: by a part of 2^-24, or by half of the smallest `f32`,
/// 2^-149. The exact sum is worked out in `f64`, whose own `cols` additions
/// round by 2^-53 each.
fn limit(cols: usize) -> (f64, f64) {
    let steps = (cols / 4 + 2) as f64;
    let error = steps / 16_777_216.0;
    let own = cols as f64 * (f64::EPSILON / 2.0);
    let smallest = f64::from(f32::from_bits(1));
    (error / (1.0 - error) + own, steps * smallest)
}

/// Passes products on and compares each result with the weights as stored in
/// the file, which know nothing of panels. A result outside its bound is an
/// error. Slow: it works every product out twice more. So it calls `between`
/// after every 32 rows, for whoever has to look after something meanwhile, and
/// ends with its error.
pub struct Checked<P, B> {
    products: P,
    between: B,
    /// Products looked at, one for each vector.
    pub count: usize,
    /// How many of them have the bits that the CPU gets in the kernel's order.
    pub equal: usize,
    /// The largest error, as a part of what its bound allows.
    pub worst: f64,
}

impl<P: MatrixProduct, B: FnMut() -> Result<(), DecoderError>> Checked<P, B> {
    pub const fn new(products: P, between: B) -> Self {
        Self {
            products,
            between,
            count: 0,
            equal: 0,
            worst: 0.0,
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
            let mut equal = true;
            let weights = weight.data.chunks_exact(cols * 2);
            for (row, (weights, &result)) in weights.zip(results).enumerate() {
                let mut sums = [0f32; 4];
                let (mut exact, mut size) = (0f64, 0f64);
                for (c, (w, &x)) in weights.as_chunks().0.iter().zip(x).enumerate() {
                    let w = bf16(*w);
                    let product = f64::from(w) * f64::from(x);
                    exact += product;
                    size += product.abs();
                    sums[c % 4] = fused(w, x, sums[c % 4]);
                }
                let same = (sums[0] + sums[1]) + (sums[2] + sums[3]);
                equal &= same.to_bits() == result.to_bits();
                let off = (f64::from(result) - exact).abs();
                let most = part * size + rest;
                // What is not a number is not near enough, nor is anything
                // to a sum that is not finite.
                if off.is_nan() || off > most || !most.is_finite() {
                    return Err(DecoderError::Backend(format!(
                        "{name}, row {row}: {result:e} instead of {exact:e}, \
                         may be off by {most:e}"
                    )));
                }
                self.worst = self.worst.max(off / most);
                if row % 32 == 31 {
                    (self.between)()?;
                }
            }
            self.count += 1;
            self.equal += usize::from(equal);
        }
        Ok(())
    }
}
