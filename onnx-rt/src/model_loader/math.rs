//! The few mathematical functions the loaders need, written out because
//! `core` has none of them. Used with `std` as well, so that a model gets the
//! same tables on every target.
//!
//! The series are the Taylor series of each function on a reduced range,
//! carried until the next term is below what an `f64` can hold.

use core::f64::consts::{FRAC_PI_2, LN_2, SQRT_2};

/// `x` without its fraction.
pub(super) fn trunc(x: f64) -> f64 {
    // From 2^52 on, an `f64` has no fraction.
    if x.abs() < 4_503_599_627_370_496.0 {
        x as i64 as f64
    } else {
        x
    }
}

/// The square root of a positive, finite `x`; 0 for anything else.
pub(super) fn sqrt(x: f64) -> f64 {
    if !(x > 0.0 && x.is_finite()) {
        return 0.0;
    }
    // Halving the exponent starts Newton's method within a factor of 2.
    let mut root = f64::from_bits((x.to_bits() >> 1) + (1023 << 51));
    for _ in 0..6 {
        root = 0.5 * (root + x / root);
    }
    root
}

/// `base` to the power of `exponent`, for a positive, normal `base` and a
/// result that is a normal number.
pub(super) fn pow(base: f64, exponent: f64) -> f64 {
    exp(exponent * ln(base))
}

fn ln(x: f64) -> f64 {
    let mut exponent = ((x.to_bits() >> 52) & 0x7ff) as i64 - 1023;
    let mut m = f64::from_bits((x.to_bits() & ((1 << 52) - 1)) | (1023 << 52));
    if m > SQRT_2 {
        m *= 0.5;
        exponent += 1;
    }
    // ln m = 2 (s + s^3/3 + s^5/5 + …), with |s| below 0.172.
    let s = (m - 1.0) / (m + 1.0);
    let mut sum = 0.0;
    for k in (0..12).rev() {
        sum = sum * s * s + 1.0 / f64::from(2 * k + 1);
    }
    exponent as f64 * LN_2 + 2.0 * s * sum
}

fn exp(x: f64) -> f64 {
    let n = nearest(x / LN_2).clamp(-1022, 1023);
    let r = x - n as f64 * LN_2;
    let mut sum = 1.0;
    for k in (1..=16).rev() {
        sum = 1.0 + sum * r / f64::from(k);
    }
    sum * f64::from_bits(((n + 1023) as u64) << 52)
}

/// The sine and cosine of `x`, for |x| up to a few million.
pub(super) fn sin_cos(x: f64) -> (f64, f64) {
    // π/2 in two parts. The first has 33 bits, so its product with the number
    // of quarter turns is exact.
    let high = f64::from_bits(FRAC_PI_2.to_bits() & !((1 << 20) - 1));
    // The rest of the `f64` nearest to π/2, and what that `f64` leaves out.
    let low = (FRAC_PI_2 - high) + 6.123_233_995_736_766e-17;
    let quarters = nearest(x / FRAC_PI_2);
    let r = (x - quarters as f64 * high) - quarters as f64 * low;
    let square = r * r;
    let (mut sin, mut cos) = (1.0, 1.0);
    for k in (1..=9).rev() {
        let k = f64::from(2 * k);
        sin = 1.0 - sin * square / (k * (k + 1.0));
        cos = 1.0 - cos * square / (k * (k - 1.0));
    }
    sin *= r;
    match quarters.rem_euclid(4) {
        0 => (sin, cos),
        1 => (cos, -sin),
        2 => (-sin, -cos),
        _ => (-cos, sin),
    }
}

fn nearest(x: f64) -> i64 {
    (if x < 0.0 { x - 0.5 } else { x + 0.5 }) as i64
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::*;

    fn close(got: f64, want: f64) -> bool {
        (got - want).abs() <= want.abs() * 1e-14
    }

    #[test]
    fn truncates_like_the_standard_library() {
        for x in [
            0.0,
            0.5,
            1.0,
            1.999,
            -1.5,
            4096.0,
            1e15 + 0.5,
            1e300,
            -1e300,
        ] {
            assert_eq!(trunc(x), x.trunc(), "{x}");
        }
    }

    #[test]
    fn square_roots_agree_with_the_standard_library() {
        for n in 1..20_000 {
            let x = f64::from(n);
            assert!(close(sqrt(x), x.sqrt()), "{x}");
            assert_eq!(sqrt(x) as f32, (n as f32).sqrt(), "{x}");
        }
        for x in [1e-300, 1e-5, 3e200, f64::MAX] {
            assert!(close(sqrt(x), x.sqrt()), "{x}");
        }
        for x in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(sqrt(x), 0.0, "{x}");
        }
    }

    #[test]
    fn powers_agree_with_the_standard_library() {
        for base in [0.3, 1.0, 2.0, 10_000.0, 1_000_000.0, 10_000_000.0] {
            for i in -64..=64 {
                let e = f64::from(i) / 64.0;
                assert!(close(pow(base, e), base.powf(e)), "{base}^{e}");
            }
        }
    }

    /// The rotary tables hold `f32`s, so those are what must not change.
    #[test]
    #[cfg_attr(miri, ignore = "millions of evaluations")]
    fn rotary_angles_round_to_the_same_f32() {
        for theta in [10_000.0, 10_000_000.0] {
            for i in 0..32 {
                let f = 1.0 / pow(theta, f64::from(i) / 32.0);
                for pos in 0..32_768 {
                    let x = f64::from(pos) * f;
                    let (sin, cos) = sin_cos(x);
                    assert_eq!(sin as f32, x.sin() as f32, "sin {x}");
                    assert_eq!(cos as f32, x.cos() as f32, "cos {x}");
                }
            }
        }
        for x in [-0.1, -1.0, -5.0, -1e6, 1e6] {
            let (sin, cos) = sin_cos(x);
            assert!((sin - x.sin()).abs() < 1e-10 && (cos - x.cos()).abs() < 1e-10);
        }
    }
}
