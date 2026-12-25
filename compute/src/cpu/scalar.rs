// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Scalar reference kernels. These define the contract's results.
//!
//! Every function assumes its arguments passed
//! [`validate`](crate::contract::validate) and cannot fail. The ones a
//! back end may split across cores compute part of the output, starting
//! at element (or head) `first`.
//!
//! NaN and infinity follow IEEE 754 arithmetic through the formulas as
//! written; nothing is clamped or skipped.

use alloc::vec::Vec;

use crate::contract::{Weight, WeightEncoding};
use crate::math;

/// Rows of a float weight, read in place.
#[derive(Clone, Copy)]
pub(super) struct FloatWeight<'a> {
    data: &'a [u8],
    cols: usize,
    bf16: bool,
}

impl<'a> FloatWeight<'a> {
    /// `None` for a quantized weight.
    pub(super) fn new(weight: &'a Weight) -> Option<Self> {
        let bf16 = match weight.encoding {
            WeightEncoding::F32 => false,
            WeightEncoding::Bf16 => true,
            WeightEncoding::Q8 | WeightEncoding::Q4 => return None,
        };
        Some(FloatWeight {
            data: weight.data.as_slice(),
            cols: weight.cols,
            bf16,
        })
    }

    /// Fold `f` over the elements of row `r`, in column order.
    #[inline(always)]
    fn for_each(&self, r: usize, mut f: impl FnMut(usize, f32)) {
        let width = self.cols * if self.bf16 { 2 } else { 4 };
        let row = &self.data[r * width..(r + 1) * width];
        if self.bf16 {
            for (i, b) in row.chunks_exact(2).enumerate() {
                let bits = u16::from_le_bytes([b[0], b[1]]);
                f(i, f32::from_bits(u32::from(bits) << 16));
            }
        } else {
            for (i, b) in row.chunks_exact(4).enumerate() {
                f(i, f32::from_le_bytes([b[0], b[1], b[2], b[3]]));
            }
        }
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).fold(0.0, |sum, (x, y)| sum + x * y)
}

/// `out[t, :] = scale · table[tokens[t], :]`
pub(super) fn embed(tokens: &[u32], table: FloatWeight<'_>, scale: f32, out: &mut [f32]) {
    for (&id, row) in tokens.iter().zip(out.chunks_exact_mut(table.cols)) {
        table.for_each(id as usize, |i, v| row[i] = v * scale);
    }
}

/// `out[r, o] = scale · Σ_i x[r, i] · w[o, i]`, for the elements of the
/// `[rows, outputs]` result from flat index `first` on.
pub(super) fn linear(
    x: &[f32],
    w: FloatWeight<'_>,
    outputs: usize,
    scale: f32,
    first: usize,
    out: &mut [f32],
) {
    for (n, y) in out.iter_mut().enumerate() {
        let (r, o) = ((first + n) / outputs, (first + n) % outputs);
        let x_row = &x[r * w.cols..(r + 1) * w.cols];
        let mut sum = 0.0f32;
        w.for_each(o, |i, v| sum += x_row[i] * v);
        *y = sum * scale;
    }
}

/// `out[r, i] = x[r, i] · w[i] / sqrt(mean(x[r, :]²) + epsilon)`
pub(super) fn rms_norm(x: &[f32], w: FloatWeight<'_>, epsilon: f32, out: &mut [f32]) {
    for (row, out) in x.chunks_exact(w.cols).zip(out.chunks_exact_mut(w.cols)) {
        let mean = dot(row, row) / w.cols as f32;
        let root = math::sqrt(f64::from(mean + epsilon)) as f32;
        w.for_each(0, |i, v| out[i] = row[i] * v / root);
    }
}

/// Rotate `(x[i], x[i + d/2])` by `position · theta^(-2i/d)`.
pub(super) fn rope(
    x: &[f32],
    heads: usize,
    head_dim: usize,
    theta: f32,
    position: usize,
    out: &mut [f32],
) {
    let half = head_dim / 2;
    let ln_theta = math::ln(f64::from(theta));
    for i in 0..half {
        let frequency = math::exp(-ln_theta * i as f64 / half as f64);
        let rows = x
            .chunks_exact(heads * head_dim)
            .zip(out.chunks_exact_mut(heads * head_dim));
        for (n, (x, out)) in rows.enumerate() {
            let (sin, cos) = math::sin_cos((position + n) as f64 * frequency);
            let (sin, cos) = (sin as f32, cos as f32);
            let heads = x.chunks_exact(head_dim).zip(out.chunks_exact_mut(head_dim));
            for (x, out) in heads {
                let (a, b) = (x[i], x[i + half]);
                out[i] = a * cos - b * sin;
                out[i + half] = b * cos + a * sin;
            }
        }
    }
}

/// Shape and cached state of one attention call.
pub(super) struct Attention<'a> {
    pub query: &'a [f32],
    /// Everything cached for the layer, the new rows included.
    pub keys: &'a [f32],
    pub values: &'a [f32],
    /// Positions cached before this call.
    pub past: usize,
    pub heads: usize,
    pub kv_heads: usize,
    pub head_dim: usize,
    pub scale: f32,
}

/// Attention output for whole heads, from flat `[rows, heads]` index
/// `first` on.
///
/// For query row `r`, with `t` over positions `0..=past + r`:
/// `out = Σ_t softmax_t(scale · q · k[t]) · v[t]`.
pub(super) fn attention(a: &Attention<'_>, first: usize, out: &mut [f32]) {
    let d = a.head_dim;
    let kv_width = a.kv_heads * d;
    let mut scores: Vec<f64> = Vec::new();
    for (n, out) in out.chunks_exact_mut(d).enumerate() {
        let index = first + n;
        let (row, head) = (index / a.heads, index % a.heads);
        let query = &a.query[index * d..(index + 1) * d];
        let kv_head = head / (a.heads / a.kv_heads);
        let visible = a.past + row + 1;
        let slot = |t: usize| t * kv_width + kv_head * d..t * kv_width + (kv_head + 1) * d;

        scores.clear();
        scores.extend((0..visible).map(|t| f64::from(dot(query, &a.keys[slot(t)]) * a.scale)));
        // A NaN score makes the whole row NaN, so it must not be lost
        // in the comparison.
        let max = scores.iter().fold(
            f64::NEG_INFINITY,
            |m, &s| {
                if s > m || s.is_nan() {
                    s
                } else {
                    m
                }
            },
        );
        let mut total = 0.0;
        for s in &mut scores {
            *s = math::exp(*s - max);
            total += *s;
        }
        out.fill(0.0);
        for (t, s) in scores.iter().enumerate() {
            let weight = (s / total) as f32;
            for (y, v) in out.iter_mut().zip(&a.values[slot(t)]) {
                *y += weight * v;
            }
        }
    }
}

/// `out[i] = gate[i] / (1 + e^(-gate[i])) · up[i]`
pub(super) fn gated_silu(gate: &[f32], up: &[f32], out: &mut [f32]) {
    for ((g, u), y) in gate.iter().zip(up).zip(out) {
        let g = f64::from(*g);
        *y = (g / (1.0 + math::exp(-g))) as f32 * u;
    }
}

/// `out[i] = x[i] + alpha · y[i]`
pub(super) fn add_scaled(x: &[f32], y: &[f32], alpha: f32, out: &mut [f32]) {
    for ((x, y), z) in x.iter().zip(y).zip(out) {
        *z = x + alpha * y;
    }
}

/// Indices of the `out.len()` largest logits, largest first. Equal
/// values keep index order; NaN ranks below every number.
pub(super) fn select(logits: &[f32], out: &mut [u32]) {
    let above = |a: f32, b: f32| a > b || (b.is_nan() && !a.is_nan());
    let mut found = 0;
    for (i, &value) in logits.iter().enumerate() {
        if found == out.len() && !above(value, logits[out[found - 1] as usize]) {
            continue;
        }
        found = (found + 1).min(out.len());
        let mut at = found - 1;
        while at > 0 && above(value, logits[out[at - 1] as usize]) {
            out[at] = out[at - 1];
            at -= 1;
        }
        out[at] = i as u32;
    }
}
