// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! One row of weights times a vector, worked out twice at once: as the GPU's
//! kernel `mv_panel` does it, bit for bit, and so exactly that the kernel's
//! roundings can be judged by it.
//!
//! The second pass of step 10 on the Orin does this for every product of an
//! answer, 11.8 thousand million multiplications on one core. So there is a
//! version for NEON beside the portable one. Both give the same bits.

use super::panels::{bf16, fused};

/// What one row comes to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Row {
    /// What the kernel must give: four sums side by side, each step rounded
    /// once, then `(a + b) + (c + d)`.
    pub kernel: f32,
    /// The sum of the products. Each product is exact in `f64`; the additions
    /// round.
    pub exact: f64,
    /// The sum of the absolute products.
    pub size: f64,
}

/// Column `c` belongs to sum `c % 4` of each.
#[derive(Debug, Clone, Copy, Default)]
struct Sums {
    kernel: [f32; 4],
    exact: [f64; 4],
    size: [f64; 4],
}

impl Sums {
    #[inline(always)]
    fn add(&mut self, w: &[[u8; 2]], x: &[f32]) {
        for (c, (w, &x)) in w.iter().zip(x).enumerate() {
            let w = bf16(*w);
            let product = f64::from(w) * f64::from(x);
            self.exact[c % 4] += product;
            self.size[c % 4] += product.abs();
            self.kernel[c % 4] = fused(w, x, self.kernel[c % 4]);
        }
    }

    #[inline(always)]
    fn total(self) -> Row {
        let Self {
            kernel,
            exact,
            size,
        } = self;
        Row {
            kernel: (kernel[0] + kernel[1]) + (kernel[2] + kernel[3]),
            exact: (exact[0] + exact[1]) + (exact[2] + exact[3]),
            size: (size[0] + size[1]) + (size[2] + size[3]),
        }
    }
}

/// `weights` holds `x.len()` BF16. Panics if it has another length.
pub(super) fn row(weights: &[u8], x: &[f32]) -> Row {
    assert_eq!(weights.len(), x.len() * 2);
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    return neon::row(weights, x);
    #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
    portable(weights, x)
}

#[cfg(any(test, not(all(target_arch = "aarch64", target_feature = "neon"))))]
fn portable(weights: &[u8], x: &[f32]) -> Row {
    let mut sums = Sums::default();
    sums.add(weights.as_chunks().0, x);
    sums.total()
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
mod neon {
    use super::{Row, Sums};
    use core::arch::aarch64::*;

    pub fn row(weights: &[u8], x: &[f32]) -> Row {
        let (w, w_rest) = weights.as_chunks::<8>();
        let (x, x_rest) = x.as_chunks::<4>();
        let mut sums = Sums::default();
        // SAFETY: the build has NEON. Each load is as long as the array that it
        // starts at, and each store as its two or four numbers. None of them
        // needs an alignment.
        unsafe {
            let mut kernel = vdupq_n_f32(0.0);
            let mut exact = [vdupq_n_f64(0.0); 2];
            let mut size = exact;
            for (w, x) in w.iter().zip(x) {
                let w = vreinterpretq_f32_u32(vshll_n_u16::<16>(vreinterpret_u16_u8(vld1_u8(
                    w.as_ptr(),
                ))));
                let x = vld1q_f32(x.as_ptr());
                kernel = vfmaq_f32(kernel, w, x);
                let low = (vcvt_f64_f32(vget_low_f32(w)), vcvt_f64_f32(vget_low_f32(x)));
                let high = (vcvt_high_f64_f32(w), vcvt_high_f64_f32(x));
                for (i, (w, x)) in [low, high].into_iter().enumerate() {
                    // The product is exact, so these two round once, too.
                    let product = vmulq_f64(w, x);
                    exact[i] = vaddq_f64(exact[i], product);
                    size[i] = vaddq_f64(size[i], vabsq_f64(product));
                }
            }
            vst1q_f32(sums.kernel.as_mut_ptr(), kernel);
            for i in 0..2 {
                vst1q_f64(sums.exact[2 * i..][..2].as_mut_ptr(), exact[i]);
                vst1q_f64(sums.size[2 * i..][..2].as_mut_ptr(), size[i]);
            }
        }
        sums.add(w_rest.as_chunks().0, x_rest);
        sums.total()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    /// BF16 weights and a vector of any bits, or of usual sizes.
    fn numbers(seed: u64, cols: usize, usual: bool) -> (Vec<u8>, Vec<f32>) {
        let mut state = seed.wrapping_mul(2).wrapping_add(1);
        let mut number = |exponents: u32| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let bits = (state >> 16) as u32;
            let near = bits & 0x807f_ffff | (127 - (state >> 48) as u32 % exponents) << 23;
            if usual {
                near
            } else {
                bits
            }
        };
        let weights = (0..cols).flat_map(|_| {
            let [_, _, low, high] = number(12).to_le_bytes();
            [low, high]
        });
        let weights = weights.collect();
        (
            weights,
            (0..cols).map(|_| f32::from_bits(number(30))).collect(),
        )
    }

    /// The version that this machine takes against the portable one. That says
    /// something on AArch64 only; the boots of `test-orin-gpu.sh` compare it with
    /// the stand-in for the GPU.
    #[test]
    fn both_versions_give_the_same_bits() {
        let bits = |row: Row| {
            // Which bits a number has that is none is nobody's business.
            let only = |x: f64| if x.is_nan() { u64::MAX } else { x.to_bits() };
            [f64::from(row.kernel), row.exact, row.size].map(only)
        };
        for cols in (0..40).chain([1024, 2048]) {
            for seed in 0..if cfg!(miri) { 2 } else { 200 } {
                for usual in [true, false] {
                    let (weights, x) = numbers(seed, cols, usual);
                    let (got, want) = (row(&weights, &x), portable(&weights, &x));
                    assert_eq!(bits(got), bits(want), "{cols} {seed}: {got:?} {want:?}");
                }
            }
        }
    }

    #[test]
    fn the_kernel_s_sums_are_those_of_a_fused_multiply_add() {
        for seed in 0..if cfg!(miri) { 2 } else { 200 } {
            let (weights, x) = numbers(seed, 1024, true);
            let mut sums = [0f32; 4];
            for (c, (w, x)) in weights.as_chunks().0.iter().zip(&x).enumerate() {
                sums[c % 4] = bf16(*w).mul_add(*x, sums[c % 4]);
            }
            let want = (sums[0] + sums[1]) + (sums[2] + sums[3]);
            assert_eq!(row(&weights, &x).kernel.to_bits(), want.to_bits());
        }
    }

    #[test]
    fn every_place_counts_once() {
        for cols in 1..=24 {
            for at in 0..cols {
                let mut x = alloc::vec![0.0; cols];
                x[at] = -3.0;
                let weights: Vec<u8> = (0..cols)
                    .flat_map(|c| f32::to_le_bytes(c as f32 + 1.0)[2..].to_vec())
                    .collect();
                let all = 3.0 * (at as f64 + 1.0);
                let want = Row {
                    kernel: -all as f32,
                    exact: -all,
                    size: all,
                };
                assert_eq!(row(&weights, &x), want, "{cols} {at}");
            }
        }
    }

    #[test]
    #[should_panic]
    fn another_length_panics() {
        row(&[0; 6], &[1.0; 4]);
    }
}
