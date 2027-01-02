// Copyright 2027 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Sequence numbers: arithmetic that wraps, and initial values that cannot be
//! guessed.

use smallaios_security::crypto::csprng::{Csprng, CsprngError};
use smallaios_security::crypto::sha3::sha3_256;

use super::segment::TcpEndpoint;

/// Signed distance from `from` to `to` on the 32-bit sequence circle.
///
/// Positive when `to` is ahead. The result is widened so that callers can add
/// a segment length to it without overflow.
pub(super) fn distance(from: u32, to: u32) -> i64 {
    i64::from(to.wrapping_sub(from) as i32)
}

/// Sequence numbers the clock part moves on per millisecond (one every four
/// microseconds, RFC 9293 section 3.4.1).
const STEPS_PER_MS: u64 = 250;

/// Makes initial sequence numbers as RFC 6528 describes: a clock plus a keyed
/// hash of the two ends.
///
/// The key is drawn once from the security crate's random generator. Someone
/// who opens connections of their own learns nothing about the numbers used
/// towards another peer, and no randomness is used up per connection.
pub struct SequenceSource {
    secret: [u8; 32],
}

impl SequenceSource {
    /// Draw the key from `rng`.
    ///
    /// # Errors
    ///
    /// Whatever the generator reports, above all
    /// [`CsprngError::NotSeeded`]. There is no fallback: without randomness
    /// there are no sequence numbers and so no TCP.
    pub fn new(rng: &mut Csprng) -> Result<Self, CsprngError> {
        let mut secret = [0u8; 32];
        rng.generate(&mut secret)?;
        Ok(Self { secret })
    }

    /// The initial sequence number for a connection between two ends.
    pub(super) fn initial(&self, now_ms: u64, local: TcpEndpoint, remote: TcpEndpoint) -> u32 {
        let mut input = [0u8; 32 + 2 * TcpEndpoint::ENCODED_LEN];
        input[..32].copy_from_slice(&self.secret);
        let ends = &mut input[32..];
        ends[..TcpEndpoint::ENCODED_LEN].copy_from_slice(&local.encode());
        ends[TcpEndpoint::ENCODED_LEN..].copy_from_slice(&remote.encode());
        let digest = sha3_256(&input);
        let bytes = digest.as_bytes();
        let hash = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        hash.wrapping_add(now_ms.wrapping_mul(STEPS_PER_MS) as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::super::testutil::{client_end, sequence_source, server_end};
    use super::*;

    #[test]
    fn distance_wraps() {
        assert_eq!(distance(10, 15), 5);
        assert_eq!(distance(15, 10), -5);
        assert_eq!(distance(u32::MAX, 4), 5);
        assert_eq!(distance(4, u32::MAX), -5);
        assert_eq!(distance(0, 0x8000_0000), i64::from(i32::MIN));
    }

    #[test]
    fn an_unseeded_generator_gives_no_sequence_source() {
        assert!(matches!(
            SequenceSource::new(&mut Csprng::new()),
            Err(CsprngError::NotSeeded)
        ));
    }

    #[test]
    fn numbers_depend_on_key_ends_and_time() {
        let a = sequence_source(1);
        let b = sequence_source(2);
        let (local, remote) = (server_end(), client_end(4000));
        let first = a.initial(0, local, remote);
        assert_eq!(a.initial(0, local, remote), first);
        assert_ne!(b.initial(0, local, remote), first);
        assert_ne!(a.initial(0, local, client_end(4001)), first);
        assert_ne!(a.initial(0, remote, local), first);
        assert_eq!(a.initial(4, local, remote), first.wrapping_add(1000));
        // The clock part wraps instead of overflowing.
        let _ = a.initial(u64::MAX, local, remote);
    }
}
