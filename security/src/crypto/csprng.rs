// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! SHAKE256-based cryptographically secure pseudo-random number generator.
//!
//! This CSPRNG uses SHAKE256 as its core extendable-output function. It is:
//!
//! - Seeded from the operating system in hosted builds (`getentropy`), and
//!   from the CPU on bare metal (RDRAND on x86-64, RNDR on AArch64)
//! - Unusable without a complete seed: a missing or failing source is an
//!   error, never a constant or partly filled seed
//! - Backtracking-resistant (reseeding supported)
//! - Deterministic from a given seed (for testing)
//!
//! # Design
//!
//! The CSPRNG maintains an internal SHAKE256 XOF state. Bytes are produced
//! by squeezing the XOF. Reseeding is accomplished by absorbing additional
//! entropy into a new SHAKE256 instance mixed with the previous state.
//!
//! # Security Properties
//!
//! - 256-bit security level (SHAKE256)
//! - Forward secrecy via periodic reseeding
//! - No state recovery from output (XOF is one-way)

use super::sha3::Shake256;
use core::fmt;

/// Seed length in bytes.
pub const CSPRNG_SEED_LEN: usize = 32;

/// Maximum bytes to generate before mandatory reseed.
pub const CSPRNG_RESEED_INTERVAL: u64 = 1 << 20; // 1 MiB

/// Number of bytes squeezed from old state during reseed for forward secrecy.
const RESEED_STATE_BYTES: usize = 64;

// ─── Error Type ──────────────────────────────────────────────────────────────

/// Errors from CSPRNG operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CsprngError {
    /// Invalid seed length (must be 32 bytes).
    InvalidSeedLength,
    /// Reseed required (generation limit reached).
    ReseedRequired,
    /// Requested output length is zero.
    ZeroLength,
    /// CSPRNG not yet seeded.
    NotSeeded,
    /// This build or this CPU has no random source to seed from.
    EntropySourceMissing,
    /// The random source exists but did not deliver a complete seed.
    EntropySourceFailed,
}

impl fmt::Display for CsprngError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSeedLength => write!(
                f,
                "invalid seed length (expected {} bytes)",
                CSPRNG_SEED_LEN
            ),
            Self::ReseedRequired => write!(f, "reseed required: generation limit reached"),
            Self::ZeroLength => write!(f, "requested output length is zero"),
            Self::NotSeeded => write!(f, "CSPRNG not seeded"),
            Self::EntropySourceMissing => {
                write!(f, "no random source available to seed the CSPRNG")
            }
            Self::EntropySourceFailed => {
                write!(f, "random source failed; the CSPRNG was not seeded")
            }
        }
    }
}

// ─── Types ───────────────────────────────────────────────────────────────────

/// A 32-byte CSPRNG seed.
#[derive(Clone, PartialEq, Eq)]
pub struct CsprngSeed {
    bytes: [u8; CSPRNG_SEED_LEN],
}

impl CsprngSeed {
    /// Create a seed from a 32-byte array.
    pub fn from_bytes(bytes: [u8; CSPRNG_SEED_LEN]) -> Self {
        Self { bytes }
    }

    /// Create a seed from a byte slice, validating length.
    pub fn from_slice(slice: &[u8]) -> Result<Self, CsprngError> {
        if slice.len() != CSPRNG_SEED_LEN {
            return Err(CsprngError::InvalidSeedLength);
        }
        let mut bytes = [0u8; CSPRNG_SEED_LEN];
        bytes.copy_from_slice(slice);
        Ok(Self { bytes })
    }

    /// Return the seed bytes.
    pub fn as_bytes(&self) -> &[u8; CSPRNG_SEED_LEN] {
        &self.bytes
    }
}

impl fmt::Debug for CsprngSeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CsprngSeed([REDACTED])")
    }
}

/// SHAKE256-based CSPRNG state.
///
/// Generates cryptographically secure random bytes by squeezing a
/// SHAKE256 XOF seeded from hardware entropy or an explicit seed.
pub struct Csprng {
    /// Whether the CSPRNG has been seeded.
    seeded: bool,
    /// Bytes generated since last (re)seed.
    bytes_generated: u64,
    /// Internal SHAKE256 XOF state used for squeezing random bytes.
    xof: Shake256,
}

impl Csprng {
    /// Create a new, unseeded CSPRNG.
    ///
    /// Must call `seed()` or `seed_from_hardware()` before generating bytes.
    pub const fn new() -> Self {
        Self {
            seeded: false,
            bytes_generated: 0,
            xof: Shake256::new(),
        }
    }

    /// Seed the CSPRNG with a 32-byte seed.
    ///
    /// This initializes the internal SHAKE256 XOF by absorbing the seed
    /// along with a domain separator to bind the usage context.
    pub fn seed(&mut self, seed: &CsprngSeed) -> Result<(), CsprngError> {
        let mut xof = Shake256::new();
        // Domain separator so CSPRNG output differs from raw SHAKE256
        xof.absorb(b"SmallAIOS-CSPRNG-v1")
            .expect("fresh SHAKE256 absorb cannot fail");
        xof.absorb(seed.as_bytes())
            .expect("SHAKE256 absorb cannot fail");
        self.xof = xof;
        self.seeded = true;
        self.bytes_generated = 0;
        Ok(())
    }

    /// Seed from the platform's random source.
    ///
    /// This is the preferred way to initialize the CSPRNG in production.
    /// It reads 32 bytes and uses them as the seed:
    ///
    /// - hosted (container mode): `getentropy` of the operating system, on
    ///   every architecture;
    /// - bare metal and UEFI: RDRAND on x86-64 (after a CPUID check), RNDR
    ///   on AArch64 (after an ID-register check, with its status flag);
    /// - everything else, RISC-V included: no source yet.
    ///
    /// # Errors
    ///
    /// - `EntropySourceMissing` if there is no source
    /// - `EntropySourceFailed` if the source did not deliver a full seed
    ///
    /// After an error an unseeded generator stays unseeded, and one that
    /// already had a seed keeps its state.
    pub fn seed_from_hardware(&mut self) -> Result<(), CsprngError> {
        self.seed_with(entropy::fill)
    }

    /// Seed from whatever `fill` writes, or not at all if it fails.
    fn seed_with(
        &mut self,
        fill: impl FnOnce(&mut [u8; CSPRNG_SEED_LEN]) -> Result<(), CsprngError>,
    ) -> Result<(), CsprngError> {
        let mut seed = CsprngSeed::from_bytes([0u8; CSPRNG_SEED_LEN]);
        let result = fill(&mut seed.bytes).and_then(|()| {
            // A complete but constant seed is a broken source as well.
            if seed.bytes.iter().all(|&b| b == seed.bytes[0]) {
                Err(CsprngError::EntropySourceFailed)
            } else {
                self.seed(&seed)
            }
        });
        // Also wipes what a source wrote before it failed.
        for byte in seed.bytes.iter_mut() {
            // SAFETY: `byte` is a valid, exclusively borrowed `u8`.
            unsafe { core::ptr::write_volatile(byte, 0) };
        }
        result
    }

    /// Generate random bytes into the output buffer.
    ///
    /// # Errors
    ///
    /// - `NotSeeded` if `seed()` has not been called
    /// - `ReseedRequired` if the generation limit has been reached
    /// - `ZeroLength` if `out` is empty
    pub fn generate(&mut self, out: &mut [u8]) -> Result<(), CsprngError> {
        if !self.seeded {
            return Err(CsprngError::NotSeeded);
        }
        if out.is_empty() {
            return Err(CsprngError::ZeroLength);
        }
        if self.bytes_generated >= CSPRNG_RESEED_INTERVAL {
            return Err(CsprngError::ReseedRequired);
        }

        self.xof.squeeze(out).expect("SHAKE256 squeeze cannot fail");
        self.bytes_generated += out.len() as u64;
        Ok(())
    }

    /// Reseed the CSPRNG by mixing additional entropy into the state.
    ///
    /// Combines the current state with new entropy to provide forward secrecy.
    /// Squeezes bytes from the old XOF and mixes them with the new entropy
    /// into a fresh SHAKE256 instance.
    pub fn reseed(&mut self, entropy: &CsprngSeed) -> Result<(), CsprngError> {
        if !self.seeded {
            return Err(CsprngError::NotSeeded);
        }

        // Squeeze some bytes from the current state for mixing
        let mut old_state = [0u8; RESEED_STATE_BYTES];
        self.xof
            .squeeze(&mut old_state)
            .expect("SHAKE256 squeeze cannot fail");

        // Create a new XOF, absorb domain separator + old state + new entropy
        let mut xof = Shake256::new();
        xof.absorb(b"SmallAIOS-CSPRNG-reseed-v1")
            .expect("fresh SHAKE256 absorb cannot fail");
        xof.absorb(&old_state).expect("SHAKE256 absorb cannot fail");
        xof.absorb(entropy.as_bytes())
            .expect("SHAKE256 absorb cannot fail");

        self.xof = xof;
        self.bytes_generated = 0;
        Ok(())
    }

    /// Return the number of bytes generated since the last (re)seed.
    pub fn bytes_generated(&self) -> u64 {
        self.bytes_generated
    }

    /// Check if the CSPRNG has been seeded.
    pub fn is_seeded(&self) -> bool {
        self.seeded
    }

    /// Check if reseeding is required.
    pub fn needs_reseed(&self) -> bool {
        self.bytes_generated >= CSPRNG_RESEED_INTERVAL
    }
}

impl Default for Csprng {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for Csprng {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Csprng")
            .field("seeded", &self.seeded)
            .field("bytes_generated", &self.bytes_generated)
            .field("state", &"[REDACTED]")
            .finish()
    }
}

// ─── Random sources ──────────────────────────────────────────────────────────

/// Platform random sources. Exactly one `fill` exists per target.
mod entropy {
    use super::{CsprngError, CSPRNG_SEED_LEN};

    /// Tries per 64-bit word before a CPU source counts as failed (Intel
    /// recommends 10 for RDRAND; RNDR gets the same).
    #[cfg(any(
        test,
        not(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))
    ))]
    const ATTEMPTS: usize = 10;

    /// Ask the operating system.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
    pub(super) fn fill(buf: &mut [u8; CSPRNG_SEED_LEN]) -> Result<(), CsprngError> {
        extern "C" {
            fn getentropy(buf: *mut u8, buflen: usize) -> i32;
        }
        // SAFETY: `buf` is valid for writes of `buf.len()` bytes, which is
        // below the 256-byte limit of getentropy(3).
        let status = unsafe { getentropy(buf.as_mut_ptr(), buf.len()) };
        check_status(status)
    }

    /// Turn the C status of `getentropy` into a result.
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
    pub(super) fn check_status(status: i32) -> Result<(), CsprngError> {
        if status == 0 {
            Ok(())
        } else {
            Err(CsprngError::EntropySourceFailed)
        }
    }

    /// Fill `buf` from a source of 64-bit words. `next` returns `None` when
    /// the source had no value ready.
    #[cfg(any(
        test,
        not(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))
    ))]
    #[cfg_attr(
        not(any(test, target_arch = "x86_64", target_arch = "aarch64")),
        allow(dead_code)
    )]
    pub(super) fn fill_from_words(
        buf: &mut [u8; CSPRNG_SEED_LEN],
        present: bool,
        mut next: impl FnMut() -> Option<u64>,
    ) -> Result<(), CsprngError> {
        if !present {
            return Err(CsprngError::EntropySourceMissing);
        }
        for chunk in buf.chunks_exact_mut(8) {
            let word = (0..ATTEMPTS)
                .find_map(|_| next())
                .ok_or(CsprngError::EntropySourceFailed)?;
            chunk.copy_from_slice(&word.to_le_bytes());
        }
        Ok(())
    }

    /// RDRAND, if CPUID reports it.
    #[cfg(all(
        target_arch = "x86_64",
        not(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))
    ))]
    pub(super) fn fill(buf: &mut [u8; CSPRNG_SEED_LEN]) -> Result<(), CsprngError> {
        // CPUID.01H:ECX.RDRAND[bit 30]. Leaf 1 exists on every x86-64 CPU.
        #[allow(unused_unsafe)] // safe to call on newer toolchains
        // SAFETY: CPUID is available on every x86-64 CPU.
        let present = unsafe { core::arch::x86_64::__cpuid(1) }.ecx & (1 << 30) != 0;
        fill_from_words(buf, present, || {
            let value: u64;
            let ok: u8;
            // SAFETY: only reached when CPUID reports RDRAND; the
            // instruction touches nothing but the two outputs and flags.
            unsafe {
                core::arch::asm!(
                    "rdrand {value}",
                    "setc {ok}",
                    value = out(reg) value,
                    ok = out(reg_byte) ok,
                    options(nomem, nostack),
                );
            }
            (ok != 0).then_some(value)
        })
    }

    /// RNDR (FEAT_RNG), if the ID register reports it. Runs at EL1 or
    /// above, where the ID register can be read.
    #[cfg(all(
        target_arch = "aarch64",
        not(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))
    ))]
    pub(super) fn fill(buf: &mut [u8; CSPRNG_SEED_LEN]) -> Result<(), CsprngError> {
        let isar0: u64;
        // SAFETY: reading an ID register has no side effect.
        unsafe {
            core::arch::asm!(
                "mrs {id}, id_aa64isar0_el1",
                id = out(reg) isar0,
                options(nomem, nostack, preserves_flags),
            );
        }
        // ID_AA64ISAR0_EL1.RNDR is bits [63:60]; non-zero = implemented.
        fill_from_words(buf, (isar0 >> 60) & 0xF != 0, || {
            let value: u64;
            let ok: u64;
            // SAFETY: only reached when the CPU implements RNDR. The read
            // sets NZCV to 0b0000 on success and to 0b0100 (Z set) when no
            // value could be returned in time.
            unsafe {
                core::arch::asm!(
                    "mrs {value}, s3_3_c2_c4_0",
                    "cset {ok}, ne",
                    value = out(reg) value,
                    ok = out(reg) ok,
                    options(nomem, nostack),
                );
            }
            (ok != 0).then_some(value)
        })
    }

    /// No source is wired up for this target (RISC-V has none yet).
    #[cfg(not(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "freebsd",
        target_arch = "x86_64",
        target_arch = "aarch64"
    )))]
    pub(super) fn fill(_buf: &mut [u8; CSPRNG_SEED_LEN]) -> Result<(), CsprngError> {
        Err(CsprngError::EntropySourceMissing)
    }
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    #[test]
    fn csprng_seed_from_bytes() {
        let seed = CsprngSeed::from_bytes([0x42; CSPRNG_SEED_LEN]);
        assert_eq!(seed.as_bytes()[0], 0x42);
        assert_eq!(seed.as_bytes().len(), CSPRNG_SEED_LEN);
    }

    #[test]
    fn csprng_seed_from_slice_valid() {
        let bytes = [0xAB; CSPRNG_SEED_LEN];
        let seed = CsprngSeed::from_slice(&bytes).unwrap();
        assert_eq!(seed.as_bytes(), &bytes);
    }

    #[test]
    fn csprng_seed_from_slice_invalid() {
        assert_eq!(
            CsprngSeed::from_slice(&[0u8; 16]),
            Err(CsprngError::InvalidSeedLength)
        );
    }

    #[test]
    fn csprng_seed_debug_redacted() {
        let seed = CsprngSeed::from_bytes([0xFF; CSPRNG_SEED_LEN]);
        let debug = format!("{:?}", seed);
        assert_eq!(debug, "CsprngSeed([REDACTED])");
    }

    #[test]
    fn csprng_new_is_unseeded() {
        let rng = Csprng::new();
        assert!(!rng.is_seeded());
        assert_eq!(rng.bytes_generated(), 0);
    }

    #[test]
    fn csprng_generate_without_seed_fails() {
        let mut rng = Csprng::new();
        let mut buf = [0u8; 32];
        assert_eq!(rng.generate(&mut buf), Err(CsprngError::NotSeeded));
    }

    #[test]
    fn csprng_reseed_without_seed_fails() {
        let mut rng = Csprng::new();
        let entropy = CsprngSeed::from_bytes([0; CSPRNG_SEED_LEN]);
        assert_eq!(rng.reseed(&entropy), Err(CsprngError::NotSeeded));
    }

    #[test]
    fn csprng_seed_and_generate() {
        let mut rng = Csprng::new();
        let seed = CsprngSeed::from_bytes([0x01; CSPRNG_SEED_LEN]);
        rng.seed(&seed).unwrap();

        assert!(rng.is_seeded());

        let mut buf = [0u8; 32];
        rng.generate(&mut buf).unwrap();

        // Output should not be all zeros (seed was non-zero)
        assert!(
            buf.iter().any(|&b| b != 0),
            "output should not be all zeros"
        );
        assert_eq!(rng.bytes_generated(), 32);
    }

    #[test]
    fn csprng_deterministic() {
        let seed = CsprngSeed::from_bytes([0xAA; CSPRNG_SEED_LEN]);

        let mut rng1 = Csprng::new();
        rng1.seed(&seed).unwrap();
        let mut out1 = [0u8; 64];
        rng1.generate(&mut out1).unwrap();

        let mut rng2 = Csprng::new();
        rng2.seed(&seed).unwrap();
        let mut out2 = [0u8; 64];
        rng2.generate(&mut out2).unwrap();

        assert_eq!(out1, out2, "same seed should produce same output");
    }

    #[test]
    fn csprng_different_seeds_different_output() {
        let seed_a = CsprngSeed::from_bytes([0x01; CSPRNG_SEED_LEN]);
        let seed_b = CsprngSeed::from_bytes([0x02; CSPRNG_SEED_LEN]);

        let mut rng_a = Csprng::new();
        rng_a.seed(&seed_a).unwrap();
        let mut out_a = [0u8; 32];
        rng_a.generate(&mut out_a).unwrap();

        let mut rng_b = Csprng::new();
        rng_b.seed(&seed_b).unwrap();
        let mut out_b = [0u8; 32];
        rng_b.generate(&mut out_b).unwrap();

        assert_ne!(
            out_a, out_b,
            "different seeds should produce different output"
        );
    }

    #[test]
    fn csprng_generate_empty_fails() {
        let mut rng = Csprng::new();
        let seed = CsprngSeed::from_bytes([0x01; CSPRNG_SEED_LEN]);
        rng.seed(&seed).unwrap();

        assert_eq!(rng.generate(&mut []), Err(CsprngError::ZeroLength));
    }

    #[test]
    fn csprng_reseed_changes_output() {
        let seed = CsprngSeed::from_bytes([0x01; CSPRNG_SEED_LEN]);
        let mut rng = Csprng::new();
        rng.seed(&seed).unwrap();

        let mut out_before = [0u8; 32];
        rng.generate(&mut out_before).unwrap();

        // Reseed with new entropy
        let entropy = CsprngSeed::from_bytes([0xFF; CSPRNG_SEED_LEN]);
        rng.reseed(&entropy).unwrap();

        assert_eq!(rng.bytes_generated(), 0);

        let mut out_after = [0u8; 32];
        rng.generate(&mut out_after).unwrap();

        assert_ne!(out_before, out_after, "output after reseed should differ");
    }

    #[test]
    fn csprng_bytes_generated_tracks() {
        let mut rng = Csprng::new();
        let seed = CsprngSeed::from_bytes([0x42; CSPRNG_SEED_LEN]);
        rng.seed(&seed).unwrap();

        let mut buf = [0u8; 100];
        rng.generate(&mut buf).unwrap();
        assert_eq!(rng.bytes_generated(), 100);

        rng.generate(&mut buf).unwrap();
        assert_eq!(rng.bytes_generated(), 200);
    }

    #[test]
    fn csprng_debug_format() {
        let rng = Csprng::new();
        let debug = format!("{:?}", rng);
        assert!(debug.contains("Csprng"));
        assert!(debug.contains("REDACTED"));
    }

    #[test]
    fn csprng_constants() {
        assert_eq!(CSPRNG_SEED_LEN, 32);
        assert_eq!(CSPRNG_RESEED_INTERVAL, 1 << 20);
    }

    #[test]
    fn csprng_default_is_unseeded() {
        let rng = Csprng::default();
        assert!(!rng.is_seeded());
        assert_eq!(rng.bytes_generated(), 0);
    }

    #[test]
    fn csprng_needs_reseed_false_initially() {
        let mut rng = Csprng::new();
        let seed = CsprngSeed::from_bytes([0x42; CSPRNG_SEED_LEN]);
        rng.seed(&seed).unwrap();
        assert!(!rng.needs_reseed());
    }

    #[test]
    fn csprng_error_display_all() {
        assert_eq!(
            format!("{}", CsprngError::InvalidSeedLength),
            "invalid seed length (expected 32 bytes)"
        );
        assert_eq!(
            format!("{}", CsprngError::ReseedRequired),
            "reseed required: generation limit reached"
        );
        assert_eq!(
            format!("{}", CsprngError::ZeroLength),
            "requested output length is zero"
        );
        assert_eq!(format!("{}", CsprngError::NotSeeded), "CSPRNG not seeded");
        assert_eq!(
            format!("{}", CsprngError::EntropySourceMissing),
            "no random source available to seed the CSPRNG"
        );
        assert_eq!(
            format!("{}", CsprngError::EntropySourceFailed),
            "random source failed; the CSPRNG was not seeded"
        );
    }

    #[cfg_attr(miri, ignore)]
    #[test]
    fn csprng_seed_from_operating_system() {
        let mut out = [[0u8; 32]; 2];
        for buf in out.iter_mut() {
            let mut rng = Csprng::new();
            rng.seed_from_hardware().unwrap();
            assert!(rng.is_seeded());
            rng.generate(buf).unwrap();
            assert_eq!(rng.bytes_generated(), 32);
        }
        assert_ne!(out[0], out[1], "two seeds must differ");
    }

    /// Seeding through `fill` must fail with `expected` and leave the
    /// generator unable to produce a single byte.
    fn assert_stays_unseeded(
        expected: CsprngError,
        fill: impl FnOnce(&mut [u8; CSPRNG_SEED_LEN]) -> Result<(), CsprngError>,
    ) {
        let mut rng = Csprng::new();
        assert_eq!(rng.seed_with(fill), Err(expected));
        assert!(!rng.is_seeded());
        let mut buf = [0u8; 32];
        assert_eq!(rng.generate(&mut buf), Err(CsprngError::NotSeeded));
        assert_eq!(buf, [0u8; 32]);
    }

    #[test]
    fn csprng_missing_cpu_source_refused() {
        assert_stays_unseeded(CsprngError::EntropySourceMissing, |buf| {
            entropy::fill_from_words(buf, false, || panic!("source must not be read"))
        });
    }

    #[test]
    fn csprng_failing_cpu_source_refused() {
        let mut calls = 0;
        assert_stays_unseeded(CsprngError::EntropySourceFailed, |buf| {
            entropy::fill_from_words(buf, true, || {
                calls += 1;
                None
            })
        });
        assert_eq!(calls, 10, "one word is retried ten times, then given up");
    }

    #[test]
    fn csprng_partly_filled_seed_refused() {
        let mut words = [Some(1u64), Some(2), Some(3)].into_iter();
        assert_stays_unseeded(CsprngError::EntropySourceFailed, |buf| {
            entropy::fill_from_words(buf, true, || words.next().flatten())
        });
    }

    #[test]
    fn csprng_constant_seed_refused() {
        // Zeros, and the all-ones that some CPUs return after a resume.
        for word in [0, u64::MAX] {
            assert_stays_unseeded(CsprngError::EntropySourceFailed, |buf| {
                entropy::fill_from_words(buf, true, || Some(word))
            });
        }
    }

    #[test]
    fn csprng_failing_operating_system_refused() {
        assert_stays_unseeded(CsprngError::EntropySourceFailed, |_| {
            entropy::check_status(-1)
        });
    }

    #[test]
    fn csprng_cpu_source_is_retried() {
        let mut n = 0u64;
        let mut rng = Csprng::new();
        rng.seed_with(|buf| {
            entropy::fill_from_words(buf, true, || {
                n += 1;
                n.is_multiple_of(3).then_some(n)
            })
        })
        .unwrap();
        assert!(rng.is_seeded());
        assert_eq!(n, 12, "every third read delivers one of the four words");
    }

    #[test]
    fn csprng_failed_reseed_keeps_the_old_state() {
        let seed = CsprngSeed::from_bytes([7; CSPRNG_SEED_LEN]);
        let (mut a, mut b) = (Csprng::new(), Csprng::new());
        a.seed(&seed).unwrap();
        b.seed(&seed).unwrap();
        assert!(a
            .seed_with(|_| Err(CsprngError::EntropySourceFailed))
            .is_err());
        let (mut x, mut y) = ([0u8; 32], [0u8; 32]);
        a.generate(&mut x).unwrap();
        b.generate(&mut y).unwrap();
        assert_eq!(x, y);
    }

    #[test]
    fn csprng_seed_equality() {
        let s1 = CsprngSeed::from_bytes([0xAA; CSPRNG_SEED_LEN]);
        let s2 = CsprngSeed::from_bytes([0xAA; CSPRNG_SEED_LEN]);
        let s3 = CsprngSeed::from_bytes([0xBB; CSPRNG_SEED_LEN]);
        assert_eq!(s1, s2);
        assert_ne!(s1, s3);
    }

    #[test]
    fn csprng_multiple_generates() {
        let mut rng = Csprng::new();
        let seed = CsprngSeed::from_bytes([0x42; CSPRNG_SEED_LEN]);
        rng.seed(&seed).unwrap();

        let mut buf1 = [0u8; 16];
        let mut buf2 = [0u8; 16];
        rng.generate(&mut buf1).unwrap();
        rng.generate(&mut buf2).unwrap();
        // Sequential outputs should differ
        assert_ne!(buf1, buf2);
        assert_eq!(rng.bytes_generated(), 32);
    }
}
