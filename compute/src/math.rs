// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Elementary functions for the reference kernels.
//!
//! `core` has no `sqrt`, `exp` or `sin`, and the reference must not
//! depend on a platform maths library. These work in `f64` and are
//! accurate to far better than half an `f32` step over the ranges the
//! kernels use, so an `f32` result is the correctly rounded one in all
//! but rare halfway cases.

use core::f64::consts::{FRAC_2_PI, LN_2, SQRT_2};

/// `ln 2`, split so that `k * LN2_HI` is exact for any exponent `k`.
const LN2_HI: f64 = f64::from_bits(0x3FE6_2E42_FEE0_0000);
const LN2_LO: f64 = f64::from_bits(0x3DEA_39EF_3579_3C76);

/// `π/2`, split so that `k * PIO2_HI` is exact for `|k| < 2^20`.
const PIO2_HI: f64 = f64::from_bits(0x3FF9_21FB_5440_0000);
const PIO2_LO: f64 = f64::from_bits(0x3DD0_B461_1A62_6331);

/// Nearest integer, halves away from zero. `x` must fit an `i64`.
fn round(x: f64) -> i64 {
    (if x < 0.0 { x - 0.5 } else { x + 0.5 }) as i64
}

/// Square root. NaN for negative input. Subnormal `f64` input is not
/// supported (no `f32` maps to one).
pub(crate) fn sqrt(x: f64) -> f64 {
    if x.is_nan() || x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 || x == f64::INFINITY {
        return x;
    }
    // Halving the exponent gives a guess within a few percent; Newton's
    // method then doubles the correct digits each round.
    let mut y = f64::from_bits((x.to_bits() >> 1) + 0x1FF8_0000_0000_0000);
    for _ in 0..5 {
        y = 0.5 * (y + x / y);
    }
    y
}

/// `e^x`. Results below the normal `f64` range are flushed to zero.
pub(crate) fn exp(x: f64) -> f64 {
    if x.is_nan() {
        return x;
    }
    if x > 709.0 {
        return f64::INFINITY;
    }
    if x < -708.0 {
        return 0.0;
    }
    let k = round(x / LN_2);
    let r = (x - k as f64 * LN2_HI) - k as f64 * LN2_LO;
    // |r| <= 0.35, so the first dropped term is below 1e-17.
    let mut sum = 1.0;
    for n in (1..=13).rev() {
        sum = 1.0 + sum * r / f64::from(n);
    }
    sum * f64::from_bits(((k + 1023) as u64) << 52)
}

/// Natural logarithm of a positive, finite, normal number.
pub(crate) fn ln(x: f64) -> f64 {
    let bits = x.to_bits();
    let mut exponent = (bits >> 52) as i64 - 1023;
    let mut m = f64::from_bits((bits & 0x000F_FFFF_FFFF_FFFF) | 0x3FF0_0000_0000_0000);
    if m > SQRT_2 {
        m *= 0.5;
        exponent += 1;
    }
    // ln m = 2 atanh((m-1)/(m+1)), with |s| <= 0.172.
    let s = (m - 1.0) / (m + 1.0);
    let s2 = s * s;
    let mut sum = 0.0;
    for n in (0..=12).rev() {
        sum = sum * s2 + 1.0 / f64::from(2 * n + 1);
    }
    exponent as f64 * LN2_HI + (exponent as f64 * LN2_LO + 2.0 * s * sum)
}

/// `(sin x, cos x)` for `|x| < 2^20`.
pub(crate) fn sin_cos(x: f64) -> (f64, f64) {
    let k = round(x * FRAC_2_PI);
    let r = (x - k as f64 * PIO2_HI) - k as f64 * PIO2_LO;
    let r2 = r * r;
    // |r| <= π/4, so the first dropped terms are below 1e-17.
    let (mut s, mut c) = (1.0, 1.0);
    for n in (1..=8).rev() {
        let n = f64::from(n);
        s = 1.0 - s * r2 / ((2.0 * n) * (2.0 * n + 1.0));
        c = 1.0 - c * r2 / ((2.0 * n - 1.0) * (2.0 * n));
    }
    s *= r;
    match k & 3 {
        0 => (s, c),
        1 => (c, -s),
        2 => (-s, -c),
        _ => (-c, s),
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    fn close(got: f64, want: f64) -> bool {
        (got - want).abs() <= 1e-14 * want.abs().max(1e-2)
    }

    #[test]
    fn matches_the_platform_library() {
        for i in 0..20_000 {
            let t = f64::from(i) / 20_000.0;
            let x = (t - 0.5) * 1400.0;
            assert!(close(exp(x) / x.exp(), 1.0), "exp {x}");
            let x = (t * 80.0 - 40.0).exp();
            assert!(close(sqrt(x) / x.sqrt(), 1.0), "sqrt {x}");
            assert!(close(ln(x), x.ln()), "ln {x}: {} {}", ln(x), x.ln());
            let x = (t - 0.5) * 2.0 * 1_048_575.0;
            let (s, c) = sin_cos(x);
            assert!((s - x.sin()).abs() < 1e-14, "sin {x}");
            assert!((c - x.cos()).abs() < 1e-14, "cos {x}");
        }
    }

    #[test]
    fn special_values() {
        assert_eq!(sqrt(0.0), 0.0);
        assert_eq!(sqrt(f64::INFINITY), f64::INFINITY);
        assert!(sqrt(-1.0).is_nan() && sqrt(f64::NAN).is_nan());
        assert_eq!(exp(f64::INFINITY), f64::INFINITY);
        assert_eq!(exp(f64::NEG_INFINITY), 0.0);
        assert_eq!(exp(0.0), 1.0);
        assert!(exp(f64::NAN).is_nan());
        assert_eq!(ln(1.0), 0.0);
        assert_eq!(sin_cos(0.0), (0.0, 1.0));
    }
}
