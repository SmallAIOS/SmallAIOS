// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Next-token sampling: greedy, temperature, top-k and top-p (nucleus).
//!
//! Deterministic for a given seed. The generator is a small
//! non-cryptographic PRNG (SplitMix64); sampling randomness is not a
//! security boundary.

use alloc::vec::Vec;

use crate::operators::expf_approx;

/// Sampling parameters for one generation request.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SamplingParams {
    /// Logit divisor. `0.0` (or less, or NaN) selects the arg-max token.
    pub temperature: f32,
    /// Keep only the `k` most likely tokens. `0` disables the filter.
    pub top_k: usize,
    /// Keep the smallest set of tokens whose cumulative probability
    /// exceeds `p`. `1.0` (or more) disables the filter.
    pub top_p: f32,
    /// Seed for the random generator.
    pub seed: u64,
}

impl Default for SamplingParams {
    fn default() -> Self {
        SamplingParams {
            temperature: 1.0,
            top_k: 0,
            top_p: 1.0,
            seed: 0,
        }
    }
}

impl SamplingParams {
    /// Greedy decoding: always the arg-max token.
    pub fn greedy() -> Self {
        SamplingParams {
            temperature: 0.0,
            ..Self::default()
        }
    }
}

/// A stateful sampler. Each call to [`Sampler::sample`] advances the
/// random generator, so a fixed seed reproduces a whole sequence.
#[derive(Debug, Clone)]
pub struct Sampler {
    params: SamplingParams,
    state: u64,
}

impl Sampler {
    /// Create a sampler with the given parameters.
    pub fn new(params: SamplingParams) -> Self {
        Sampler {
            params,
            state: params.seed,
        }
    }

    /// The parameters this sampler was built with.
    pub fn params(&self) -> &SamplingParams {
        &self.params
    }

    /// SplitMix64 step.
    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `[0, 1)` with 24 bits of resolution.
    fn next_unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Index of the largest logit; ties resolve to the lowest index.
    /// NaN logits are never selected. `None` for an empty slice or one
    /// with no comparable value.
    pub fn argmax(logits: &[f32]) -> Option<u32> {
        let mut best: Option<(usize, f32)> = None;
        for (i, &v) in logits.iter().enumerate() {
            if v.is_nan() {
                continue;
            }
            if best.is_none_or(|(_, b)| v > b) {
                best = Some((i, v));
            }
        }
        best.map(|(i, _)| i as u32)
    }

    /// The candidate set after temperature, top-k and top-p, as
    /// `(token id, probability)` sorted by descending probability and
    /// renormalized to sum to 1. Empty if no logit is usable.
    ///
    /// A temperature that is not a positive number (zero, negative or
    /// NaN) leaves the arg-max token as the only candidate. `+inf`
    /// logits (an overflow in the model) share all of the probability
    /// equally between them.
    pub fn candidates(&self, logits: &[f32]) -> Vec<(u32, f32)> {
        let temperature = self.params.temperature;
        if temperature.is_nan() || temperature <= 0.0 {
            return Self::argmax(logits)
                .map(|id| (id, 1.0))
                .into_iter()
                .collect();
        }
        let mut items: Vec<(u32, f32)> = logits
            .iter()
            .enumerate()
            .filter(|(_, v)| !v.is_nan() && **v != f32::NEG_INFINITY)
            .map(|(i, &v)| (i as u32, v))
            .collect();
        if items.is_empty() {
            return items;
        }
        // Descending by logit, ties by ascending id, for determinism.
        items.sort_unstable_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(core::cmp::Ordering::Equal)
                .then(a.0.cmp(&b.0))
        });
        if self.params.top_k > 0 && self.params.top_k < items.len() {
            items.truncate(self.params.top_k);
        }
        // Softmax of logits / temperature, shifted by the maximum.
        let max = items[0].1;
        if max == f32::INFINITY {
            // `inf - inf` is NaN; the infinite logits outweigh the rest.
            items.retain(|item| item.1 == f32::INFINITY);
        }
        let mut sum = 0.0f32;
        for item in &mut items {
            let p = if max == f32::INFINITY {
                1.0
            } else {
                expf_approx((item.1 - max) / temperature)
            };
            item.1 = p;
            sum += p;
        }
        for item in &mut items {
            item.1 /= sum;
        }
        if self.params.top_p < 1.0 {
            let mut cumulative = 0.0f32;
            let mut keep = items.len();
            for (i, item) in items.iter().enumerate() {
                cumulative += item.1;
                if cumulative > self.params.top_p {
                    keep = i + 1;
                    break;
                }
            }
            items.truncate(keep.max(1));
            let kept: f32 = items.iter().map(|i| i.1).sum();
            for item in &mut items {
                item.1 /= kept;
            }
        }
        items
    }

    /// Choose the next token from `logits`. `None` if `logits` has no
    /// usable entry.
    pub fn sample(&mut self, logits: &[f32]) -> Option<u32> {
        // NaN compares false with everything: treat it like zero.
        if self.params.temperature.is_nan() || self.params.temperature <= 0.0 {
            return Self::argmax(logits);
        }
        let candidates = self.candidates(logits);
        let last = candidates.last()?.0;
        let r = self.next_unit();
        let mut cumulative = 0.0f32;
        for &(id, p) in &candidates {
            cumulative += p;
            if r < cumulative {
                return Some(id);
            }
        }
        // Rounding left r just above the accumulated total.
        Some(last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn params(temperature: f32, top_k: usize, top_p: f32, seed: u64) -> SamplingParams {
        SamplingParams {
            temperature,
            top_k,
            top_p,
            seed,
        }
    }

    #[test]
    fn greedy_selects_max() {
        let mut s = Sampler::new(SamplingParams::greedy());
        assert_eq!(s.sample(&[0.1, 2.5, -1.0, 2.4]), Some(1));
        // Ties resolve to the lowest index; NaN is never chosen.
        assert_eq!(s.sample(&[3.0, 3.0]), Some(0));
        assert_eq!(s.sample(&[f32::NAN, 1.0]), Some(1));
        assert_eq!(s.sample(&[]), None);
        assert_eq!(s.sample(&[f32::NAN]), None);
    }

    #[test]
    fn top_k_restricts_candidates() {
        let s = Sampler::new(params(1.0, 2, 1.0, 0));
        let c = s.candidates(&[1.0, 5.0, 3.0, 4.0]);
        let ids: Vec<u32> = c.iter().map(|x| x.0).collect();
        assert_eq!(ids, vec![1, 3]);
        let total: f32 = c.iter().map(|x| x.1).sum();
        assert!((total - 1.0).abs() < 1e-5);
    }

    #[test]
    fn top_k_one_is_greedy_for_any_seed() {
        for seed in 0..20 {
            let mut s = Sampler::new(params(1.5, 1, 1.0, seed));
            assert_eq!(s.sample(&[0.0, 1.0, 9.0, 2.0]), Some(2));
        }
    }

    #[test]
    fn top_p_keeps_smallest_set_exceeding_threshold() {
        // Probabilities ≈ 0.5, 0.25, 0.125, 0.125 (logits = ln p).
        let ln2 = core::f32::consts::LN_2;
        let logits = [-ln2, -2.0 * ln2, -3.0 * ln2, -3.0 * ln2];
        let ids = |p: f32| -> Vec<u32> {
            Sampler::new(params(1.0, 0, p, 0))
                .candidates(&logits)
                .iter()
                .map(|x| x.0)
                .collect()
        };
        assert_eq!(ids(0.4), vec![0]);
        assert_eq!(ids(0.6), vec![0, 1]);
        assert_eq!(ids(0.8), vec![0, 1, 2]);
        assert_eq!(ids(1.0), vec![0, 1, 2, 3]);
        // Renormalized after truncation.
        let c = Sampler::new(params(1.0, 0, 0.6, 0)).candidates(&logits);
        assert!((c[0].1 - 2.0 / 3.0).abs() < 1e-3);
    }

    #[test]
    fn temperature_sharpens_and_flattens() {
        let logits = [2.0, 1.0, 0.0];
        let p_at = |t: f32| Sampler::new(params(t, 0, 1.0, 0)).candidates(&logits)[0].1;
        assert!(p_at(0.5) > p_at(1.0));
        assert!(p_at(1.0) > p_at(2.0));
        // T = 1 is the plain softmax: e^2 / (e^2 + e + 1).
        assert!((p_at(1.0) - 0.665_240_9).abs() < 2e-3);
    }

    #[test]
    fn same_seed_reproduces_sequence_and_seeds_differ() {
        let logits = [0.0f32; 50];
        let run = |seed: u64| -> Vec<u32> {
            let mut s = Sampler::new(params(1.0, 0, 1.0, seed));
            (0..32).map(|_| s.sample(&logits).unwrap()).collect()
        };
        assert_eq!(run(7), run(7));
        assert_ne!(run(7), run(8));
    }

    #[test]
    fn sampling_frequencies_follow_probabilities() {
        // p ≈ 0.731 / 0.269.
        let logits = [1.0, 0.0];
        let mut s = Sampler::new(params(1.0, 0, 1.0, 42));
        let n = 4000;
        let zeros = (0..n).filter(|_| s.sample(&logits) == Some(0)).count();
        let frac = zeros as f32 / n as f32;
        assert!((frac - 0.731).abs() < 0.03, "observed {frac}");
    }

    #[test]
    fn infinite_logit_is_always_sampled() {
        for seed in 0..20 {
            let mut s = Sampler::new(params(1.0, 0, 1.0, seed));
            assert_eq!(s.sample(&[f32::INFINITY, 0.0, -5.0]), Some(0));
            let mut s = Sampler::new(params(0.7, 2, 0.9, seed));
            assert_eq!(s.sample(&[-5.0, 0.0, f32::INFINITY]), Some(2));
        }
        let s = Sampler::new(params(1.0, 0, 1.0, 0));
        assert_eq!(s.candidates(&[f32::INFINITY, 0.0, -5.0]), vec![(0, 1.0)]);
        // Several infinite logits share the probability; nothing else does.
        let c = s.candidates(&[f32::INFINITY, 3.0, f32::INFINITY, f32::NAN]);
        assert_eq!(c, vec![(0, 0.5), (2, 0.5)]);
        let mut s = Sampler::new(params(1.0, 0, 1.0, 11));
        let mut seen = [0usize; 4];
        for _ in 0..200 {
            seen[s
                .sample(&[f32::INFINITY, 3.0, f32::INFINITY, f32::NAN])
                .unwrap() as usize] += 1;
        }
        assert!(seen[0] > 50 && seen[2] > 50 && seen[1] == 0 && seen[3] == 0);
    }

    #[test]
    fn nan_temperature_is_greedy() {
        for seed in 0..20 {
            let mut s = Sampler::new(params(f32::NAN, 0, 1.0, seed));
            assert_eq!(s.sample(&[5.0, 0.0, -5.0]), Some(0));
            assert_eq!(s.sample(&[0.0, f32::NAN, 7.0]), Some(2));
        }
        // The candidate set agrees with what `sample` does.
        for t in [f32::NAN, 0.0, -1.0] {
            let s = Sampler::new(params(t, 0, 1.0, 0));
            assert_eq!(s.candidates(&[5.0, 9.0, -5.0]), vec![(1, 1.0)]);
            assert!(s.candidates(&[f32::NAN]).is_empty());
        }
        // An infinite temperature is a uniform choice, not an error.
        let c = Sampler::new(params(f32::INFINITY, 0, 1.0, 0)).candidates(&[5.0, 9.0]);
        assert!(c.iter().all(|x| (x.1 - 0.5).abs() < 1e-6));
    }

    #[test]
    fn masked_logits_are_never_sampled() {
        let mut s = Sampler::new(params(1.0, 0, 1.0, 3));
        for _ in 0..200 {
            let id = s.sample(&[f32::NEG_INFINITY, 0.0, f32::NAN, 0.0]).unwrap();
            assert!(id == 1 || id == 3);
        }
        assert_eq!(s.sample(&[f32::NEG_INFINITY, f32::NAN]), None);
    }
}
