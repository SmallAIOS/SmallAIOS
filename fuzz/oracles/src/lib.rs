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

/// An error that shows the input unless both sides are equal.
pub fn same<T: PartialEq + AsHex>(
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
        "{what} differs\n  ours   = {}\n  theirs = {}\ninput:{input}",
        ours.as_hex(),
        theirs.as_hex()
    ))
}

pub fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

pub trait AsHex {
    fn as_hex(&self) -> String;
}

impl AsHex for Vec<u8> {
    fn as_hex(&self) -> String {
        hex(self)
    }
}

impl AsHex for bool {
    fn as_hex(&self) -> String {
        self.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[should_panic(
        expected = "round 0: sum differs\n  ours   = 01\n  theirs = 02\ninput:\n  x = ab"
    )]
    fn a_difference_prints_the_input() {
        check("demo", 1, |_| {
            same("sum", &vec![1], &vec![2], &[("x", &[0xab])])
        });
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
