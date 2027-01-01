// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! SHA-3-256, SHA-3-512, SHAKE128 and SHAKE256 (FIPS 202), for whole bytes.
//!
//! This module provides the foundational hash primitives for SmallAIOS:
//!
//! - **SHA-3-256**: A 256-bit cryptographic hash function producing a 32-byte digest.
//! - **SHA-3-512**: The same with a 64-byte digest; ML-KEM uses it as `G`.
//! - **SHAKE256**: An extendable-output function (XOF) that can produce arbitrary-length output.
//! - **SHAKE128**: The faster XOF that ML-KEM and ML-DSA use to expand their matrix.
//!
//! All are built on the Keccak-f\[1600\] permutation with 24 rounds. The Keccak
//! state is a 5x5 array of 64-bit lanes (1600 bits total). The rate (block size)
//! is 136 bytes for SHA-3-256 and SHAKE256, 72 for SHA-3-512 and 168 for SHAKE128.
//! SHA-3 and SHAKE differ in the domain separation byte.
//!
//! The NIST ACVP vectors for all four run in `crypto/kat/hashes.rs`.
//!
//! # Security Properties
//!
//! - SHA-3-256: 256-bit preimage resistance, 128-bit collision resistance
//! - SHAKE256: Arbitrary output length with 256-bit security level
//!
//! # References
//!
//! - FIPS 202: SHA-3 Standard
//! - <https://keccak.team/keccak_specs_summary.html>

#![allow(unused)]

use core::fmt;

// ─── Constants ───────────────────────────────────────────────────────────────

/// SHA-3-256 output length in bytes.
pub const SHA3_256_DIGEST_LEN: usize = 32;

/// SHA-3-256 rate in bytes: (1600 - 2*256) / 8 = 136.
pub const SHA3_256_RATE: usize = 136;

/// SHA-3-512 output length in bytes.
pub const SHA3_512_DIGEST_LEN: usize = 64;

/// SHA-3-512 rate in bytes: (1600 - 2*512) / 8 = 72.
pub const SHA3_512_RATE: usize = 72;

/// SHAKE128 rate in bytes: (1600 - 2*128) / 8 = 168.
pub const SHAKE128_RATE: usize = 168;

/// SHAKE256 rate in bytes: (1600 - 2*256) / 8 = 136.
pub const SHAKE256_RATE: usize = 136;

/// Domain separation byte for SHA-3.
const SHA3_DOMAIN: u8 = 0x06;

/// Domain separation byte for SHAKE.
const SHAKE_DOMAIN: u8 = 0x1F;

/// Number of Keccak-f[1600] rounds.
const KECCAK_ROUNDS: usize = 24;

/// Keccak-f[1600] round constants (iota step).
const RC: [u64; KECCAK_ROUNDS] = [
    0x0000_0000_0000_0001,
    0x0000_0000_0000_8082,
    0x8000_0000_0000_808A,
    0x8000_0000_8000_8000,
    0x0000_0000_0000_808B,
    0x0000_0000_8000_0001,
    0x8000_0000_8000_8081,
    0x8000_0000_0000_8009,
    0x0000_0000_0000_008A,
    0x0000_0000_0000_0088,
    0x0000_0000_8000_8009,
    0x0000_0000_8000_000A,
    0x0000_0000_8000_808B,
    0x8000_0000_0000_008B,
    0x8000_0000_0000_8089,
    0x8000_0000_0000_8003,
    0x8000_0000_0000_8002,
    0x8000_0000_0000_0080,
    0x0000_0000_0000_800A,
    0x8000_0000_8000_000A,
    0x8000_0000_8000_8081,
    0x8000_0000_0000_8080,
    0x0000_0000_8000_0001,
    0x8000_0000_8000_8008,
];

/// Rotation offsets for the rho step, indexed as ROTATIONS[x][y].
const ROTATIONS: [[u32; 5]; 5] = [
    [0, 36, 3, 41, 18],
    [1, 44, 10, 45, 2],
    [62, 6, 43, 15, 61],
    [28, 55, 25, 21, 56],
    [27, 20, 39, 8, 14],
];

// ─── Error Type ──────────────────────────────────────────────────────────────

/// Errors from SHA-3 / SHAKE operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sha3Error {
    /// Output buffer too small for the requested digest.
    BufferTooSmall,
    /// Attempted to finalize an already-finalized state.
    AlreadyFinalized,
    /// Attempted to absorb after squeezing (SHAKE).
    InvalidState,
}

impl fmt::Display for Sha3Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BufferTooSmall => write!(f, "output buffer too small"),
            Self::AlreadyFinalized => write!(f, "state already finalized"),
            Self::InvalidState => write!(f, "invalid state transition"),
        }
    }
}

// ─── Keccak State ────────────────────────────────────────────────────────────

/// The Keccak-f[1600] state: 25 lanes of 64 bits each (5x5 grid).
///
/// Lane indexing: `state[x + 5*y]` where x, y in 0..5.
#[derive(Clone)]
struct KeccakState {
    lanes: [u64; 25],
}

impl KeccakState {
    /// Create a zeroed Keccak state.
    const fn new() -> Self {
        Self { lanes: [0u64; 25] }
    }

    /// theta step: compute column parities and XOR into the state.
    #[inline]
    fn theta(a: &mut [u64; 25]) {
        let mut c = [0u64; 5];
        for x in 0..5 {
            c[x] = a[x] ^ a[x + 5] ^ a[x + 10] ^ a[x + 15] ^ a[x + 20];
        }
        let mut d = [0u64; 5];
        for x in 0..5 {
            d[x] = c[(x + 4) % 5] ^ c[(x + 1) % 5].rotate_left(1);
        }
        for x in 0..5 {
            for y in 0..5 {
                a[x + 5 * y] ^= d[x];
            }
        }
    }

    /// rho and pi steps combined: rotate lanes and rearrange into buffer b.
    #[inline]
    fn rho_pi(a: &[u64; 25]) -> [u64; 25] {
        let mut b = [0u64; 25];
        for x in 0..5 {
            for y in 0..5 {
                let lane = a[x + 5 * y].rotate_left(ROTATIONS[x][y]);
                b[y + 5 * ((2 * x + 3 * y) % 5)] = lane;
            }
        }
        b
    }

    /// chi step: non-linear mixing of lanes.
    #[inline]
    fn chi(a: &mut [u64; 25], b: &[u64; 25]) {
        for x in 0..5 {
            for y in 0..5 {
                a[x + 5 * y] = b[x + 5 * y] ^ ((!b[(x + 1) % 5 + 5 * y]) & b[(x + 2) % 5 + 5 * y]);
            }
        }
    }

    /// iota step: XOR round constant into lane (0,0).
    #[inline]
    fn iota(a: &mut [u64; 25], rc: u64) {
        a[0] ^= rc;
    }

    /// Apply the Keccak-f[1600] permutation (24 rounds).
    fn permute(&mut self) {
        let a = &mut self.lanes;

        for rc in &RC {
            Self::theta(a);
            let b = Self::rho_pi(a);
            Self::chi(a, &b);
            Self::iota(a, *rc);
        }
    }

    /// XOR a block of bytes into the state (little-endian lane encoding).
    ///
    /// `data` must be at most `rate` bytes long.
    fn xor_block(&mut self, data: &[u8], rate: usize) {
        debug_assert!(data.len() <= rate);
        let lanes_to_xor = data.len() / 8;
        for i in 0..lanes_to_xor {
            let mut bytes = [0u8; 8];
            bytes.copy_from_slice(&data[i * 8..(i + 1) * 8]);
            self.lanes[i] ^= u64::from_le_bytes(bytes);
        }
        // Handle remaining bytes (partial lane)
        let remaining = data.len() % 8;
        if remaining > 0 {
            let mut bytes = [0u8; 8];
            let offset = lanes_to_xor * 8;
            bytes[..remaining].copy_from_slice(&data[offset..offset + remaining]);
            self.lanes[lanes_to_xor] ^= u64::from_le_bytes(bytes);
        }
    }

    /// Extract bytes from the state (little-endian lane encoding).
    fn extract(&self, out: &mut [u8], rate: usize) {
        let len = out.len().min(rate);
        let full_lanes = len / 8;
        for i in 0..full_lanes {
            let bytes = self.lanes[i].to_le_bytes();
            out[i * 8..(i + 1) * 8].copy_from_slice(&bytes);
        }
        let remaining = len % 8;
        if remaining > 0 {
            let bytes = self.lanes[full_lanes].to_le_bytes();
            let offset = full_lanes * 8;
            out[offset..offset + remaining].copy_from_slice(&bytes[..remaining]);
        }
    }
}

// ─── SHA-3-256 ───────────────────────────────────────────────────────────────

/// SHA-3-256 digest: a 32-byte hash value.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Sha3_256Digest {
    bytes: [u8; SHA3_256_DIGEST_LEN],
}

impl Sha3_256Digest {
    /// Create a digest from a 32-byte array.
    pub const fn from_bytes(bytes: [u8; SHA3_256_DIGEST_LEN]) -> Self {
        Self { bytes }
    }

    /// Return the digest as a byte slice.
    pub fn as_bytes(&self) -> &[u8; SHA3_256_DIGEST_LEN] {
        &self.bytes
    }
}

impl fmt::Debug for Sha3_256Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Sha3_256Digest(")?;
        for b in &self.bytes {
            write!(f, "{:02x}", b)?;
        }
        write!(f, ")")
    }
}

/// The Keccak sponge (FIPS 202 §4) for whole bytes, shared by SHA-3 and SHAKE.
///
/// `RATE` is the block size in bytes. The caller names the domain separation
/// byte when the input ends.
struct Sponge<const RATE: usize> {
    state: KeccakState,
    /// Partial input block, then the current output block.
    buffer: [u8; RATE],
    /// Input bytes in `buffer`.
    buf_len: usize,
    /// Output bytes of `buffer` that were already handed out.
    squeeze_offset: usize,
}

impl<const RATE: usize> Sponge<RATE> {
    const fn new() -> Self {
        Self {
            state: KeccakState::new(),
            buffer: [0u8; RATE],
            buf_len: 0,
            squeeze_offset: 0,
        }
    }

    /// Absorb input. Only valid before [`Self::finish_absorbing`].
    fn absorb(&mut self, mut data: &[u8]) {
        // Fill a partial block first.
        if self.buf_len > 0 {
            let take = (RATE - self.buf_len).min(data.len());
            self.buffer[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len < RATE {
                return;
            }
            self.state.xor_block(&self.buffer, RATE);
            self.state.permute();
            self.buf_len = 0;
        }

        // Full blocks directly from the input.
        while data.len() >= RATE {
            let (block, rest) = data.split_at(RATE);
            self.state.xor_block(block, RATE);
            self.state.permute();
            data = rest;
        }

        self.buffer[..data.len()].copy_from_slice(data);
        self.buf_len = data.len();
    }

    /// Pad the input (`domain || 10*1`) and produce the first output block.
    fn finish_absorbing(&mut self, domain: u8) {
        self.buffer[self.buf_len] = domain;
        self.buffer[self.buf_len + 1..].fill(0);
        self.buffer[RATE - 1] |= 0x80;
        self.state.xor_block(&self.buffer, RATE);
        self.next_output_block();
    }

    fn next_output_block(&mut self) {
        self.state.permute();
        self.state.extract(&mut self.buffer, RATE);
        self.squeeze_offset = 0;
    }

    /// Hand out output. Only valid after [`Self::finish_absorbing`].
    fn squeeze(&mut self, mut out: &mut [u8]) {
        while !out.is_empty() {
            if self.squeeze_offset == RATE {
                self.next_output_block();
            }
            let take = (RATE - self.squeeze_offset).min(out.len());
            let (now, rest) = out.split_at_mut(take);
            now.copy_from_slice(&self.buffer[self.squeeze_offset..self.squeeze_offset + take]);
            self.squeeze_offset += take;
            out = rest;
        }
    }
}

/// Incremental SHA-3-256 hasher.
///
/// # Example (conceptual)
///
/// ```ignore
/// let mut hasher = Sha3_256::new();
/// hasher.update(b"hello ");
/// hasher.update(b"world");
/// let digest = hasher.finalize().unwrap();
/// ```
pub struct Sha3_256 {
    sponge: Sponge<SHA3_256_RATE>,
    /// Whether finalize() has been called.
    finalized: bool,
}

impl Sha3_256 {
    /// Create a new SHA-3-256 hasher.
    pub fn new() -> Self {
        Self {
            sponge: Sponge::new(),
            finalized: false,
        }
    }

    /// Absorb input data into the hash state.
    pub fn update(&mut self, data: &[u8]) -> Result<(), Sha3Error> {
        if self.finalized {
            return Err(Sha3Error::AlreadyFinalized);
        }
        self.sponge.absorb(data);
        Ok(())
    }

    /// Finalize the hash and return the 32-byte digest.
    ///
    /// After calling this, the hasher is consumed (further updates will error).
    pub fn finalize(&mut self) -> Result<Sha3_256Digest, Sha3Error> {
        if self.finalized {
            return Err(Sha3Error::AlreadyFinalized);
        }
        self.finalized = true;
        self.sponge.finish_absorbing(SHA3_DOMAIN);
        let mut digest = [0u8; SHA3_256_DIGEST_LEN];
        self.sponge.squeeze(&mut digest);
        Ok(Sha3_256Digest::from_bytes(digest))
    }
}

impl Default for Sha3_256 {
    fn default() -> Self {
        Self::new()
    }
}

/// One-shot SHA-3-256 hash of the input data.
pub fn sha3_256(data: &[u8]) -> Sha3_256Digest {
    let mut hasher = Sha3_256::new();
    // update and finalize cannot fail on a fresh hasher
    hasher
        .update(data)
        .expect("fresh hasher update cannot fail");
    hasher
        .finalize()
        .expect("fresh hasher finalize cannot fail")
}

/// Incremental SHA-3-512 hasher.
pub struct Sha3_512 {
    sponge: Sponge<SHA3_512_RATE>,
}

impl Sha3_512 {
    /// Create a new SHA-3-512 hasher.
    pub fn new() -> Self {
        Self {
            sponge: Sponge::new(),
        }
    }

    /// Absorb input data into the hash state.
    pub fn update(&mut self, data: &[u8]) {
        self.sponge.absorb(data);
    }

    /// Finish the hash. Consumes the hasher, so it cannot be used again.
    pub fn finalize(mut self) -> [u8; SHA3_512_DIGEST_LEN] {
        self.sponge.finish_absorbing(SHA3_DOMAIN);
        let mut digest = [0u8; SHA3_512_DIGEST_LEN];
        self.sponge.squeeze(&mut digest);
        digest
    }
}

impl Default for Sha3_512 {
    fn default() -> Self {
        Self::new()
    }
}

/// One-shot SHA-3-512 hash of the input data.
pub fn sha3_512(data: &[u8]) -> [u8; SHA3_512_DIGEST_LEN] {
    let mut hasher = Sha3_512::new();
    hasher.update(data);
    hasher.finalize()
}

// ─── SHAKE128 and SHAKE256 ───────────────────────────────────────────────────

/// SHAKE extendable-output function (XOF) with a block of `RATE` bytes.
///
/// Can absorb arbitrary input and then squeeze out an arbitrary number
/// of output bytes. Once squeezing begins, no more data can be absorbed.
/// Use it as [`Shake128`] or [`Shake256`].
pub struct Shake<const RATE: usize> {
    sponge: Sponge<RATE>,
    squeezing: bool,
}

/// SHAKE128 (FIPS 202 §6.2).
pub type Shake128 = Shake<SHAKE128_RATE>;

/// SHAKE256 (FIPS 202 §6.2).
pub type Shake256 = Shake<SHAKE256_RATE>;

impl<const RATE: usize> Shake<RATE> {
    /// Create a new XOF instance.
    pub const fn new() -> Self {
        // Any other block size would be a function that FIPS 202 does not have.
        const { assert!(RATE == SHAKE128_RATE || RATE == SHAKE256_RATE) };
        Self {
            sponge: Sponge::new(),
            squeezing: false,
        }
    }

    /// Absorb input data.
    pub fn absorb(&mut self, data: &[u8]) -> Result<(), Sha3Error> {
        if self.squeezing {
            return Err(Sha3Error::InvalidState);
        }
        self.sponge.absorb(data);
        Ok(())
    }

    /// Squeeze output bytes from the XOF.
    ///
    /// Can be called multiple times to produce an arbitrary amount of output.
    pub fn squeeze(&mut self, out: &mut [u8]) -> Result<(), Sha3Error> {
        if !self.squeezing {
            self.sponge.finish_absorbing(SHAKE_DOMAIN);
            self.squeezing = true;
        }
        self.sponge.squeeze(out);
        Ok(())
    }
}

impl<const RATE: usize> Default for Shake<RATE> {
    fn default() -> Self {
        Self::new()
    }
}

/// One-shot SHAKE256: absorb `data` and squeeze `output_len` bytes.
pub fn shake256(data: &[u8], output: &mut [u8]) {
    let mut xof = Shake256::new();
    xof.absorb(data).expect("fresh SHAKE256 absorb cannot fail");
    xof.squeeze(output).expect("SHAKE256 squeeze cannot fail");
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    /// NIST test vector: SHA-3-256 of empty string.
    /// Expected: a7ffc6f8bf1ed76651c14756a061d662f580ff4de43b49fa82d80a4b80f8434a
    #[test]
    fn sha3_256_empty() {
        let digest = sha3_256(b"");
        let expected: [u8; 32] = [
            0xa7, 0xff, 0xc6, 0xf8, 0xbf, 0x1e, 0xd7, 0x66, 0x51, 0xc1, 0x47, 0x56, 0xa0, 0x61,
            0xd6, 0x62, 0xf5, 0x80, 0xff, 0x4d, 0xe4, 0x3b, 0x49, 0xfa, 0x82, 0xd8, 0x0a, 0x4b,
            0x80, 0xf8, 0x43, 0x4a,
        ];
        assert_eq!(
            digest.as_bytes(),
            &expected,
            "SHA-3-256 of empty string mismatch"
        );
    }

    /// NIST test vector: SHA-3-256 of "abc".
    /// Expected: 3a985da74fe225b2045c172d6bd390bd855f086e3e9d525b46bfe24511431532
    #[test]
    fn sha3_256_abc() {
        let digest = sha3_256(b"abc");
        let expected: [u8; 32] = [
            0x3a, 0x98, 0x5d, 0xa7, 0x4f, 0xe2, 0x25, 0xb2, 0x04, 0x5c, 0x17, 0x2d, 0x6b, 0xd3,
            0x90, 0xbd, 0x85, 0x5f, 0x08, 0x6e, 0x3e, 0x9d, 0x52, 0x5b, 0x46, 0xbf, 0xe2, 0x45,
            0x11, 0x43, 0x15, 0x32,
        ];
        assert_eq!(digest.as_bytes(), &expected, "SHA-3-256 of 'abc' mismatch");
    }

    /// Test incremental hashing matches one-shot.
    #[test]
    fn sha3_256_incremental() {
        let one_shot = sha3_256(b"hello world");

        let mut hasher = Sha3_256::new();
        hasher.update(b"hello ").unwrap();
        hasher.update(b"world").unwrap();
        let incremental = hasher.finalize().unwrap();

        assert_eq!(
            one_shot, incremental,
            "incremental hash should match one-shot"
        );
    }

    /// Test that finalizing twice returns an error.
    #[test]
    fn sha3_256_double_finalize() {
        let mut hasher = Sha3_256::new();
        hasher.update(b"data").unwrap();
        let _ = hasher.finalize().unwrap();
        assert_eq!(hasher.finalize(), Err(Sha3Error::AlreadyFinalized));
    }

    /// Test that updating after finalize returns an error.
    #[test]
    fn sha3_256_update_after_finalize() {
        let mut hasher = Sha3_256::new();
        let _ = hasher.finalize().unwrap();
        assert_eq!(hasher.update(b"data"), Err(Sha3Error::AlreadyFinalized));
    }

    /// Test multi-block input (larger than rate).
    #[test]
    fn sha3_256_multi_block() {
        // 200 bytes > 136 byte rate, exercises multi-block path
        let data = [0x42u8; 200];
        let digest = sha3_256(&data);
        // Just verify it doesn't panic and returns a 32-byte digest
        assert_eq!(digest.as_bytes().len(), 32);
    }

    /// Test exact block-size input.
    #[test]
    fn sha3_256_exact_rate() {
        let data = [0xAB; SHA3_256_RATE];
        let digest = sha3_256(&data);
        assert_eq!(digest.as_bytes().len(), 32);
    }

    /// Test SHAKE256 produces deterministic output.
    #[test]
    fn shake256_deterministic() {
        let mut out1 = [0u8; 64];
        let mut out2 = [0u8; 64];
        shake256(b"test seed", &mut out1);
        shake256(b"test seed", &mut out2);
        assert_eq!(out1, out2, "SHAKE256 should be deterministic");
    }

    /// Test SHAKE256 produces different output for different inputs.
    #[test]
    fn shake256_different_inputs() {
        let mut out1 = [0u8; 32];
        let mut out2 = [0u8; 32];
        shake256(b"input a", &mut out1);
        shake256(b"input b", &mut out2);
        assert_ne!(
            out1, out2,
            "different inputs should yield different outputs"
        );
    }

    /// Test SHAKE256 incremental squeeze.
    #[test]
    fn shake256_incremental_squeeze() {
        let mut xof = Shake256::new();
        xof.absorb(b"data").unwrap();

        let mut out_a = [0u8; 16];
        let mut out_b = [0u8; 16];
        xof.squeeze(&mut out_a).unwrap();
        xof.squeeze(&mut out_b).unwrap();

        // Concatenation should match a single 32-byte squeeze
        let mut combined = [0u8; 32];
        shake256(b"data", &mut combined);
        assert_eq!(&combined[..16], &out_a);
        assert_eq!(&combined[16..], &out_b);
    }

    /// Test SHAKE256 absorb-after-squeeze fails.
    #[test]
    fn shake256_absorb_after_squeeze() {
        let mut xof = Shake256::new();
        xof.absorb(b"data").unwrap();
        let mut out = [0u8; 8];
        xof.squeeze(&mut out).unwrap();
        assert_eq!(xof.absorb(b"more"), Err(Sha3Error::InvalidState));
    }

    /// Test SHAKE256 large output (multiple rate blocks).
    #[test]
    fn shake256_large_output() {
        let mut out = [0u8; 512]; // > 136 * 3 = 408
        shake256(b"seed", &mut out);
        // Verify not all zeros
        assert!(
            out.iter().any(|&b| b != 0),
            "SHAKE256 output should not be all zeros"
        );
    }

    /// Verify Keccak round constants count.
    #[test]
    fn keccak_round_constant_count() {
        assert_eq!(RC.len(), 24, "Keccak-f[1600] has exactly 24 rounds");
    }

    /// Verify first and last round constants.
    #[test]
    fn keccak_round_constants_spot_check() {
        assert_eq!(RC[0], 0x0000_0000_0000_0001);
        assert_eq!(RC[23], 0x8000_0000_8000_8008);
    }

    /// Test digest Debug formatting.
    #[test]
    fn sha3_256_digest_debug() {
        let digest = Sha3_256Digest::from_bytes([0u8; 32]);
        let debug = format!("{:?}", digest);
        assert!(debug.starts_with("Sha3_256Digest("));
        assert!(debug.ends_with(")"));
    }
}
