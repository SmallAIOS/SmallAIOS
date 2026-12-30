// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Where the products of activations with a model's weight matrices are
//! worked out.
//!
//! [`CpuDecoderSession`](super::CpuDecoderSession) does it on the CPU.
//! [`CpuDecoderSession::through`](super::CpuDecoderSession::through) hands
//! every one of them to another [`MatrixProduct`]; everything else stays on
//! the CPU.

use super::TensorView;
use crate::llm::generation::DecoderError;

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
