// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! How fast an answer was, from measured times, and how near another one's
//! logits are.

use core::fmt;

/// Counts and times of one answer. Times are in ticks of a counter that runs
/// at `ticks_per_second`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Speed {
    /// Tokens of the prompt, and the time until the logits after it.
    pub prompt_tokens: u64,
    pub prompt_ticks: u64,
    /// Tokens that went through the model one by one after that, and the time
    /// for them. The first token of an answer comes from the prompt's logits
    /// and costs no step, so there is one step less than tokens.
    pub steps: u64,
    pub step_ticks: u64,
    pub ticks_per_second: u64,
}

impl Speed {
    pub fn prompt_ms(&self) -> u64 {
        self.milliseconds(self.prompt_ticks)
    }

    pub fn step_ms(&self) -> u64 {
        self.milliseconds(self.step_ticks)
    }

    /// Prompt tokens per second, in hundredths. `None` without a measurement.
    pub fn prompt_rate(&self) -> Option<u64> {
        self.rate(self.prompt_tokens, self.prompt_ticks)
    }

    /// Generated tokens per second, in hundredths.
    pub fn step_rate(&self) -> Option<u64> {
        self.rate(self.steps, self.step_ticks)
    }

    /// `ticks` in milliseconds, rounded down.
    pub fn milliseconds(&self, ticks: u64) -> u64 {
        let ms = u128::from(ticks) * 1000 / u128::from(self.ticks_per_second.max(1));
        u64::try_from(ms).unwrap_or(u64::MAX)
    }

    fn rate(&self, tokens: u64, ticks: u64) -> Option<u64> {
        if tokens == 0 || ticks == 0 {
            return None;
        }
        let ticks = u128::from(ticks);
        let hundredths =
            (u128::from(tokens) * u128::from(self.ticks_per_second)).saturating_mul(100);
        u64::try_from((hundredths + ticks / 2) / ticks).ok()
    }
}

/// Two back ends with the same weights should not differ by more in any logit of
/// Granite 4.0 350M. Its usual answer came to 0.00008 at most, and one product
/// of zeros in the prompt to 0.0028 at least.
pub const USUAL_DISTANCE: f32 = 0.001;

/// The largest distance of two numbers at the same place. Infinite if they cannot
/// be compared: different lengths, or one that is no number.
pub fn farthest(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() {
        return f32::INFINITY;
    }
    a.iter().zip(b).fold(0.0, |most, (a, b)| {
        let off = (a - b).abs();
        if off.is_nan() {
            f32::INFINITY
        } else {
            most.max(off)
        }
    })
}

/// Where two runs of the same computation differ.
#[derive(Debug, Clone, Copy)]
pub struct Unlike {
    /// How many numbers, and the first of them.
    pub count: usize,
    pub first: usize,
    /// Its value in each run. None: that run has fewer numbers.
    pub values: [Option<f32>; 2],
}

/// Compares every bit: 0 is not -0 here, and a number that is none is equal to
/// itself. `None` if all are equal.
pub fn unlike(a: &[f32], b: &[f32]) -> Option<Unlike> {
    let bits = |at: usize| [a, b].map(|all| all.get(at).map(|x| x.to_bits()));
    let mut others = (0..a.len().max(b.len())).filter(|&at| bits(at)[0] != bits(at)[1]);
    let first = others.next()?;
    Some(Unlike {
        count: 1 + others.count(),
        first,
        values: bits(first).map(|x| x.map(f32::from_bits)),
    })
}

impl fmt::Display for Unlike {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} have other bits, first number {}: ",
            self.count, self.first
        )?;
        for (value, before) in self.values.into_iter().zip(["", " and then "]) {
            f.write_str(before)?;
            match value {
                Some(x) => write!(f, "{:#010x} ({x:e})", x.to_bits())?,
                None => f.write_str("nothing")?,
            }
        }
        Ok(())
    }
}

/// Text of unknown origin in one short line: at most [`Self::MOST`]
/// characters, and `?` for each that is not printable ASCII.
pub struct Foreign<'a>(pub &'a str);

impl Foreign<'_> {
    pub const MOST: usize = 300;
}

impl fmt::Display for Foreign<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use fmt::Write;
        for c in self.0.chars().take(Self::MOST) {
            let printable = c == ' ' || c.is_ascii_graphic();
            f.write_char(if printable { c } else { '?' })?;
        }
        if self.0.chars().nth(Self::MOST).is_some() {
            f.write_str("...")?;
        }
        Ok(())
    }
}

/// A rate in hundredths as `12.34`, or `unknown`.
pub struct Rate(pub Option<u64>);

impl fmt::Display for Rate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(rate) => write!(f, "{}.{:02}", rate / 100, rate % 100),
            None => f.write_str("unknown"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    /// The Orin's counter.
    const HZ: u64 = 31_250_000;

    #[test]
    fn foreign_text_stays_in_one_short_line() {
        let show = |s: &str| std::format!("{}", Foreign(s));
        assert_eq!(show("plain 'text' ~"), "plain 'text' ~");
        assert_eq!(
            show("a\r\n[tick]\u{1b}[2J\u{9b}\u{202e}\u{e9}\u{7f}"),
            "a??[tick]?[2J????"
        );
        let most = "x".repeat(Foreign::MOST);
        assert_eq!(show(&most), most);
        assert_eq!(show(&(most.clone() + "y")), most + "...");
    }

    #[test]
    fn what_cannot_be_compared_is_far_away() {
        assert_eq!(farthest(&[1.0, -2.0, 3.0], &[1.0, 2.0, 3.5]), 4.0);
        assert_eq!(farthest(&[], &[]), 0.0);
        for (a, b) in [
            (&[1.0, f32::NAN, 1.0][..], &[1.0, 1.0, 1.0][..]),
            (&[f32::INFINITY, 1.0], &[f32::INFINITY, 1.0]),
            (&[1.0, 2.0], &[1.0]),
            (&[], &[1.0]),
        ] {
            assert_eq!(farthest(a, b), f32::INFINITY, "{a:?} {b:?}");
            assert_eq!(farthest(b, a), f32::INFINITY, "{a:?} {b:?}");
        }
    }

    #[test]
    fn every_other_bit_is_found() {
        assert!(unlike(&[], &[]).is_none());
        assert!(unlike(&[1.0, f32::NAN], &[1.0, f32::NAN]).is_none());
        let found = |a: &[f32], b: &[f32]| unlike(a, b).unwrap().to_string();
        assert_eq!(
            found(&[1.0, 1.0, 2.0], &[1.0, 1f32.next_up(), 3.0]),
            "2 have other bits, first number 1: 0x3f800000 (1e0) and then 0x3f800001 \
             (1.0000001e0)"
        );
        assert_eq!(
            found(&[0.0], &[-0.0]),
            "1 have other bits, first number 0: 0x00000000 (0e0) and then 0x80000000 (-0e0)"
        );
        assert_eq!(
            found(&[1.0], &[1.0, 2.0]),
            "1 have other bits, first number 1: nothing and then 0x40000000 (2e0)"
        );
    }

    #[test]
    fn rates_and_times() {
        let speed = Speed {
            prompt_tokens: 37,
            prompt_ticks: 10 * HZ,
            steps: 7,
            step_ticks: 3 * HZ,
            ticks_per_second: HZ,
        };
        assert_eq!(speed.prompt_ms(), 10_000);
        assert_eq!(speed.step_ms(), 3_000);
        assert_eq!(Rate(speed.prompt_rate()).to_string(), "3.70");
        // 7 / 3 = 2.333…; 2 / 3 rounds up.
        assert_eq!(Rate(speed.step_rate()).to_string(), "2.33");
        let speed = Speed { steps: 2, ..speed };
        assert_eq!(Rate(speed.step_rate()).to_string(), "0.67");
        assert_eq!(Rate(Some(5)).to_string(), "0.05");
        assert_eq!(speed.milliseconds(HZ / 1000 - 1), 0);
        assert_eq!(speed.milliseconds(HZ / 1000), 1);
    }

    #[test]
    fn nothing_measured_is_unknown_and_nothing_overflows() {
        let none = Speed::default();
        assert_eq!((none.prompt_rate(), none.step_rate()), (None, None));
        assert_eq!(none.prompt_ms(), 0);
        assert_eq!(Rate(none.step_rate()).to_string(), "unknown");
        let huge = Speed {
            prompt_tokens: u64::MAX,
            prompt_ticks: 1,
            steps: 1,
            step_ticks: u64::MAX,
            ticks_per_second: u64::MAX,
        };
        assert_eq!(huge.prompt_rate(), None);
        assert_eq!(huge.step_rate(), Some(100));
        assert_eq!(huge.step_ms(), 1000);
        let slow = Speed {
            ticks_per_second: 1,
            ..huge
        };
        assert_eq!(slow.step_ms(), u64::MAX);
        assert_eq!(slow.step_rate(), Some(0));
    }
}
