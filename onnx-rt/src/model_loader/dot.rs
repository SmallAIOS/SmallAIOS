// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The dot product of activations with a row of weights in stored precision.
//! Almost all time of a decoder on the CPU is spent here.
//!
//! Several sums run side by side, because one addition cannot start before
//! the one before it has ended. This changes the order of the additions, so
//! the last bits differ from a plain loop, and between machines. On one
//! machine the result depends on the two rows and nothing else.

/// Sums side by side in the portable version.
const LANES: usize = 16;

/// `x · w`, where `weights` holds `x.len()` little-endian numbers, BF16 or
/// `f32`. Panics if it has another length.
pub(super) fn dot(x: &[f32], weights: &[u8], bf16: bool) -> f32 {
    assert_eq!(weights.len(), x.len() * if bf16 { 2 } else { 4 });
    if bf16 {
        #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
        return neon::dot_bf16(x, weights);
        #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
        lanes(x, weights.as_chunks().0, bf16_to_f32)
    } else {
        lanes(x, weights.as_chunks().0, f32::from_le_bytes)
    }
}

/// BF16 is the upper half of an `f32`.
#[inline(always)]
fn bf16_to_f32(bytes: [u8; 2]) -> f32 {
    f32::from_bits(u32::from(u16::from_le_bytes(bytes)) << 16)
}

#[inline(always)]
fn lanes<const N: usize>(x: &[f32], w: &[[u8; N]], number: impl Fn([u8; N]) -> f32) -> f32 {
    let (x, x_rest) = x.as_chunks::<LANES>();
    let (w, w_rest) = w.as_chunks::<LANES>();
    let mut sums = [0.0f32; LANES];
    for (x, w) in x.iter().zip(w) {
        for i in 0..LANES {
            sums[i] += x[i] * number(w[i]);
        }
    }
    let rest: f32 = x_rest.iter().zip(w_rest).map(|(x, w)| x * number(*w)).sum();
    sums.iter().sum::<f32>() + rest
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
mod neon {
    use super::bf16_to_f32;
    use core::arch::aarch64::*;

    /// Registers with sums. The multiply-add of the cores this is for takes
    /// four cycles and two can start in each, so eight keep it busy.
    const SUMS: usize = 8;
    const STEP: usize = SUMS * 4;

    pub fn dot_bf16(x: &[f32], weights: &[u8]) -> f32 {
        let (x, x_rest) = x.as_chunks::<STEP>();
        let (w, w_rest) = weights.as_chunks::<{ STEP * 2 }>();
        let mut total;
        // SAFETY: the build has NEON. Every load is inside the array it
        // starts in: 4 numbers from `x[4 * i]`, 8 weights from `w[16 * i]`.
        // These loads need no alignment.
        unsafe {
            let mut sums = [vdupq_n_f32(0.0); SUMS];
            for (x, w) in x.iter().zip(w) {
                let (x, w) = (x.as_ptr(), w.as_ptr());
                for i in 0..SUMS / 2 {
                    let eight = vreinterpretq_u16_u8(vld1q_u8(w.add(16 * i)));
                    let low = vshll_n_u16::<16>(vget_low_u16(eight));
                    let high = vshll_high_n_u16::<16>(eight);
                    let (a, b) = (2 * i, 2 * i + 1);
                    sums[a] =
                        vfmaq_f32(sums[a], vld1q_f32(x.add(4 * a)), vreinterpretq_f32_u32(low));
                    sums[b] = vfmaq_f32(
                        sums[b],
                        vld1q_f32(x.add(4 * b)),
                        vreinterpretq_f32_u32(high),
                    );
                }
            }
            let mut sum = sums[0];
            for more in &sums[1..] {
                sum = vaddq_f32(sum, *more);
            }
            total = vaddvq_f32(sum);
        }
        for (x, w) in x_rest.iter().zip(w_rest.as_chunks().0) {
            total += x * bf16_to_f32(*w);
        }
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    /// Different numbers of both signs and several sizes, without a library.
    fn numbers(seed: u32) -> impl Iterator<Item = f32> {
        let mut state = seed;
        core::iter::repeat_with(move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let size = [0.01, 1.0, 30.0][(state >> 29) as usize % 3];
            ((state >> 8) as f32 / (1 << 23) as f32 - 1.0) * size
        })
    }

    #[test]
    fn equals_the_plain_sum_for_every_length() {
        for length in 0..=130 {
            for seed in 0..20 {
                let x: Vec<f32> = numbers(seed).take(length).collect();
                let w: Vec<f32> = numbers(seed + 1000).take(length).collect();
                let single: Vec<u8> = w.iter().flat_map(|w| w.to_le_bytes()).collect();
                let half: Vec<u8> = w
                    .iter()
                    .flat_map(|w| w.to_le_bytes()[2..].to_vec())
                    .collect();
                for (bytes, bf16) in [(&single, false), (&half, true)] {
                    let (mut plain, mut size) = (0.0f64, 0.0f64);
                    for (i, x) in x.iter().enumerate() {
                        let w = if bf16 {
                            bf16_to_f32([bytes[2 * i], bytes[2 * i + 1]])
                        } else {
                            w[i]
                        };
                        plain += f64::from(*x) * f64::from(w);
                        size += (f64::from(*x) * f64::from(w)).abs();
                    }
                    let got = f64::from(dot(&x, bytes, bf16));
                    // Each of the additions may round once.
                    let most = size * (length + 1) as f64 * f64::from(f32::EPSILON);
                    assert!(
                        (got - plain).abs() <= most,
                        "{length} {bf16}: {got} {plain}"
                    );
                }
            }
        }
    }

    #[test]
    fn every_place_counts_once() {
        for length in 1..=130 {
            for at in 0..length {
                let mut x = alloc::vec![0.0; length];
                x[at] = 3.0;
                let w: Vec<u8> = (0..length)
                    .flat_map(|i| f32::to_le_bytes(i as f32 + 1.0)[2..].to_vec())
                    .collect();
                assert_eq!(dot(&x, &w, true), 3.0 * (at as f32 + 1.0), "{length} {at}");
            }
        }
    }

    /// Weights in a file start at any address.
    #[test]
    fn alignment_does_not_matter() {
        let x: Vec<f32> = numbers(1).take(77).collect();
        let w: Vec<u8> = numbers(2)
            .take(77)
            .flat_map(|w| w.to_le_bytes()[2..].to_vec())
            .collect();
        let expected = dot(&x, &w, true);
        for shift in 1..16 {
            let mut moved = alloc::vec![0; shift];
            moved.extend_from_slice(&w);
            assert_eq!(dot(&x, &moved[shift..], true), expected);
        }
    }

    #[test]
    #[should_panic]
    fn another_length_panics() {
        dot(&[1.0; 4], &[0; 6], true);
    }
}
