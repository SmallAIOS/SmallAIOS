// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Runs a comparison on random inputs and names the input that fails.
//!
//! The comparisons are in `tests/`. The seed is fixed, so that a pull request
//! gets the same result twice. `ORACLE_SEED` picks other inputs and
//! `ORACLE_ROUNDS` multiplies their number.

use rand_chacha::rand_core::{RngCore, SeedableRng};
use rand_chacha::ChaCha20Rng;

/// Random bytes that a comparison takes its input from.
pub struct Input(pub ChaCha20Rng);

impl Input {
    pub fn array<const N: usize>(&mut self) -> [u8; N] {
        let mut out = [0; N];
        self.0.fill_bytes(&mut out);
        out
    }

    /// A number from 0 to `max`.
    pub fn up_to(&mut self, max: usize) -> usize {
        self.0.next_u32() as usize % (max + 1)
    }

    /// Between 0 and `max` bytes.
    pub fn bytes(&mut self, max: usize) -> Vec<u8> {
        let mut out = vec![0; self.up_to(max)];
        self.0.fill_bytes(&mut out);
        out
    }

    /// Flip one bit.
    pub fn damage(&mut self, data: &mut [u8]) {
        let bit = self.up_to(data.len() * 8 - 1);
        data[bit / 8] ^= 1 << (bit % 8);
    }
}

fn setting(name: &str, default: u64) -> u64 {
    match std::env::var(name) {
        Ok(text) => text
            .parse()
            .unwrap_or_else(|_| panic!("{name}={text} is not a number")),
        Err(_) => default,
    }
}

/// Run `compare` on `rounds` random inputs.
///
/// # Panics
///
/// If the implementations disagree. The message has the seed, the round and
/// what `compare` says about the input.
pub fn check(name: &str, rounds: u64, compare: impl Fn(&mut Input) -> Result<(), String>) {
    let seed = setting("ORACLE_SEED", 1);
    let rounds = rounds * setting("ORACLE_ROUNDS", 1);
    for round in 0..rounds {
        let mut rng = ChaCha20Rng::seed_from_u64(seed);
        rng.set_stream(round);
        if let Err(message) = compare(&mut Input(rng)) {
            panic!("{name}, ORACLE_SEED={seed}, round {round}: {message}");
        }
    }
    println!("{name}: {rounds} rounds agree, ORACLE_SEED={seed}");
}

/// An error that names the place of the first difference and shows the input,
/// unless both sides are equal. The two results stay out of the message: some
/// are secrets, and the seed and the round are enough to compute them again.
pub fn same<T: PartialEq + Difference>(
    what: &str,
    ours: &T,
    theirs: &T,
    input: &[(&str, &[u8])],
) -> Result<(), String> {
    if ours == theirs {
        return Ok(());
    }
    let input: String = input
        .iter()
        .map(|(name, value)| format!("\n  {name} = {}", hex(value)))
        .collect();
    Err(format!(
        "{what} differs: {}\ninput:{input}",
        ours.difference(theirs)
    ))
}

pub fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

pub trait Difference {
    /// How `self` (ours) differs from `theirs`, without the values.
    fn difference(&self, theirs: &Self) -> String;
}

impl Difference for Vec<u8> {
    fn difference(&self, theirs: &Self) -> String {
        let at = (0..self.len().min(theirs.len()))
            .find(|&i| self[i] != theirs[i])
            .unwrap_or(self.len().min(theirs.len()));
        format!(
            "first at byte {at}, ours has {} bytes, theirs {}",
            self.len(),
            theirs.len()
        )
    }
}

impl Difference for bool {
    fn difference(&self, _theirs: &Self) -> String {
        let text = if *self {
            "ours is true, theirs false"
        } else {
            "ours is false, theirs true"
        };
        text.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[should_panic(
        expected = "round 0: sum differs: first at byte 1, ours has 2 bytes, theirs 2\ninput:\n  x = ab"
    )]
    fn a_difference_prints_the_input() {
        check("demo", 1, |_| {
            same("sum", &vec![7, 1], &vec![7, 2], &[("x", &[0xab])])
        });
    }

    #[test]
    fn a_difference_names_the_place_and_no_value() {
        let (long, short) = (vec![0xd1, 0xd2, 0xd3], vec![0xd1, 0xd2]);
        let text = long.difference(&short);
        assert_eq!(text, "first at byte 2, ours has 3 bytes, theirs 2");
        assert_eq!(true.difference(&false), "ours is true, theirs false");
        assert_eq!(false.difference(&true), "ours is false, theirs true");
    }

    #[test]
    fn rounds_have_different_input() {
        let seen = std::cell::RefCell::new(Vec::new());
        check("demo", 5, |input| {
            seen.borrow_mut().push(input.array::<8>());
            Ok(())
        });
        let mut seen = seen.into_inner();
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len() as u64, 5 * setting("ORACLE_ROUNDS", 1));
    }
}
