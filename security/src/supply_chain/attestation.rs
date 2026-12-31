// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Build attestation records (NIST SP 800-53 SA-10 asks for such records).
//!
//! A record holds the hashes and the origin of a build and gives the bytes
//! that a signature has to cover. No signer is connected and nothing checks
//! a signature, so a record is never marked as signed:
//! [`BuildAttestation::set_signature`] returns
//! [`AttestationError::SigningUnsupported`]. The tests of this crate use a
//! stand-in that takes any bytes of the right length.
//!
//! [`verify_reproducible_build`] compares the hashes of two builds.

use alloc::string::String;
use alloc::vec::Vec;

/// ML-DSA-65 signature size in bytes.
const ML_DSA_65_SIGNATURE_SIZE: usize = 3309;

/// SHA-256 hash size in bytes.
const SHA256_HASH_SIZE: usize = 32;

/// Build attestation record.
///
/// Contains all fields that are signed together to create a verifiable
/// record of a build's provenance.
#[derive(Debug, Clone)]
pub struct BuildAttestation {
    /// SHA-256 hash of the output binary.
    pub binary_hash: [u8; SHA256_HASH_SIZE],
    /// SHA-256 hash of the SBOM document.
    pub sbom_hash: [u8; SHA256_HASH_SIZE],
    /// Rust toolchain version string (e.g., "nightly-2026-02-01").
    pub toolchain_version: String,
    /// Build timestamp (nanoseconds since epoch).
    pub build_timestamp_ns: u64,
    /// Source commit hash (20 bytes, Git SHA-1).
    pub source_commit: [u8; 20],
    /// Builder identity (e.g., CI job ID or developer key fingerprint).
    pub builder_identity: String,
    /// ML-DSA-65 signature over the attestation fields.
    /// All zero in a product build.
    pub signature: [u8; ML_DSA_65_SIGNATURE_SIZE],
    /// Whether the signature field has been populated.
    pub(crate) is_signed: bool,
}

impl BuildAttestation {
    /// Create a new unsigned attestation.
    pub fn new(
        binary_hash: [u8; SHA256_HASH_SIZE],
        sbom_hash: [u8; SHA256_HASH_SIZE],
        toolchain_version: String,
        build_timestamp_ns: u64,
    ) -> Self {
        Self {
            binary_hash,
            sbom_hash,
            toolchain_version,
            build_timestamp_ns,
            source_commit: [0u8; 20],
            builder_identity: String::new(),
            signature: [0u8; ML_DSA_65_SIGNATURE_SIZE],
            is_signed: false,
        }
    }

    /// Whether the record carries a signature. Always `false` in a product
    /// build.
    pub fn is_signed(&self) -> bool {
        self.is_signed
    }

    /// Set the source commit hash.
    pub fn with_source_commit(mut self, commit: [u8; 20]) -> Self {
        self.source_commit = commit;
        self
    }

    /// Set the builder identity.
    pub fn with_builder_identity(mut self, identity: String) -> Self {
        self.builder_identity = identity;
        self
    }

    /// Serialize the attestation fields for signing.
    ///
    /// Format: binary_hash || sbom_hash || toolchain || timestamp_be ||
    /// source_commit || builder_identity. The two texts carry a u32 length
    /// in front (big endian).
    pub fn signing_payload(&self) -> SigningPayload {
        let mut data = Vec::new();
        data.extend_from_slice(&self.binary_hash);
        data.extend_from_slice(&self.sbom_hash);
        append_text(&mut data, &self.toolchain_version);
        data.extend_from_slice(&self.build_timestamp_ns.to_be_bytes());
        data.extend_from_slice(&self.source_commit);
        append_text(&mut data, &self.builder_identity);
        SigningPayload { data }
    }

    /// Mark the attestation as signed with the given signature.
    ///
    /// # Errors
    ///
    /// `SigningUnsupported` in every product build, because nobody checks
    /// that the bytes are a signature. `InvalidSignatureSize` in tests.
    pub fn set_signature(&mut self, sig: &[u8]) -> Result<(), AttestationError> {
        if !cfg!(test) {
            return Err(AttestationError::SigningUnsupported);
        }
        if sig.len() != ML_DSA_65_SIGNATURE_SIZE {
            return Err(AttestationError::InvalidSignatureSize);
        }
        self.signature[..ML_DSA_65_SIGNATURE_SIZE].copy_from_slice(sig);
        self.is_signed = true;
        Ok(())
    }

    /// Validate that all required fields are populated.
    pub fn validate(&self) -> Result<(), AttestationError> {
        if self.binary_hash == [0u8; SHA256_HASH_SIZE] {
            return Err(AttestationError::MissingBinaryHash);
        }
        if self.sbom_hash == [0u8; SHA256_HASH_SIZE] {
            return Err(AttestationError::MissingSbomHash);
        }
        if self.toolchain_version.is_empty() {
            return Err(AttestationError::MissingToolchainVersion);
        }
        if self.build_timestamp_ns == 0 {
            return Err(AttestationError::MissingTimestamp);
        }
        Ok(())
    }
}

/// Errors in attestation validation and signing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttestationError {
    MissingBinaryHash,
    MissingSbomHash,
    MissingToolchainVersion,
    MissingTimestamp,
    /// Signature size does not match ML-DSA-65.
    InvalidSignatureSize,
    /// This build has no signer and cannot check a signature.
    SigningUnsupported,
}

fn append_text(data: &mut Vec<u8>, text: &str) {
    data.extend_from_slice(&(text.len() as u32).to_be_bytes());
    data.extend_from_slice(text.as_bytes());
}

/// The bytes that a signature over a [`BuildAttestation`] has to cover.
pub struct SigningPayload {
    data: Vec<u8>,
}

impl SigningPayload {
    /// Get the payload bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.data
    }

    /// Length of the payload.
    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// Whether the payload is empty.
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
}

/// Reproducible build verification result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReproducibleBuildResult {
    /// Both builds produced identical output.
    Match,
    /// Builds produced different output.
    Mismatch,
}

/// Compare two build output hashes for reproducibility verification.
///
/// Both hashes should be SHA-256 of the final binary. Returns `Match`
/// only if every byte is identical.
pub fn verify_reproducible_build(
    build1_hash: &[u8; SHA256_HASH_SIZE],
    build2_hash: &[u8; SHA256_HASH_SIZE],
) -> ReproducibleBuildResult {
    // Constant-time comparison to avoid timing side channels
    let mut diff = 0u8;
    for i in 0..SHA256_HASH_SIZE {
        diff |= build1_hash[i] ^ build2_hash[i];
    }
    if diff == 0 {
        ReproducibleBuildResult::Match
    } else {
        ReproducibleBuildResult::Mismatch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_hash(seed: u8) -> [u8; SHA256_HASH_SIZE] {
        let mut h = [0u8; SHA256_HASH_SIZE];
        for (i, byte) in h.iter_mut().enumerate() {
            *byte = seed.wrapping_add(i as u8);
        }
        h
    }

    #[test]
    fn create_attestation() {
        let att = BuildAttestation::new(
            sample_hash(1),
            sample_hash(2),
            String::from("nightly-2026-02-01"),
            1_000_000_000,
        );
        assert!(!att.is_signed);
        assert_eq!(att.toolchain_version, "nightly-2026-02-01");
        assert_eq!(att.build_timestamp_ns, 1_000_000_000);
    }

    #[test]
    fn attestation_builder_pattern() {
        let mut commit = [0u8; 20];
        commit[0] = 0xab;
        commit[1] = 0xcd;

        let att = BuildAttestation::new(
            sample_hash(1),
            sample_hash(2),
            String::from("nightly-2026-02-01"),
            1_000_000_000,
        )
        .with_source_commit(commit)
        .with_builder_identity(String::from("ci-job-123"));

        assert_eq!(att.source_commit[0], 0xab);
        assert_eq!(att.builder_identity, "ci-job-123");
    }

    #[test]
    fn signing_payload_not_empty() {
        let att = BuildAttestation::new(
            sample_hash(1),
            sample_hash(2),
            String::from("nightly"),
            1_000,
        );
        let payload = att.signing_payload();
        assert!(!payload.is_empty());
    }

    #[test]
    fn signing_payload_deterministic() {
        let att = BuildAttestation::new(
            sample_hash(1),
            sample_hash(2),
            String::from("nightly-2026-02-01"),
            1_000_000,
        );
        let p1 = att.signing_payload();
        let p2 = att.signing_payload();
        assert_eq!(p1.as_bytes(), p2.as_bytes());
    }

    #[test]
    fn signing_payload_differs_with_different_inputs() {
        let att1 = BuildAttestation::new(
            sample_hash(1),
            sample_hash(2),
            String::from("nightly"),
            1_000,
        );
        let att2 = BuildAttestation::new(
            sample_hash(3),
            sample_hash(2),
            String::from("nightly"),
            1_000,
        );
        assert_ne!(
            att1.signing_payload().as_bytes(),
            att2.signing_payload().as_bytes()
        );
    }

    #[test]
    fn signing_payload_covers_every_field_at_any_length() {
        // The former buffer held 256 bytes and dropped the rest silently.
        let long = "x".repeat(400);
        let base = BuildAttestation::new(sample_hash(1), sample_hash(2), long, 1_000)
            .with_source_commit([7; 20])
            .with_builder_identity(String::from("ci-1"));
        let payload = base.signing_payload();
        assert_eq!(payload.len(), 32 + 32 + 4 + 400 + 8 + 20 + 4 + 4);

        let other_commit = base.clone().with_source_commit([8; 20]);
        let other_builder = base.clone().with_builder_identity(String::from("ci-2"));
        for other in [other_commit, other_builder] {
            assert_ne!(payload.as_bytes(), other.signing_payload().as_bytes());
        }
    }

    #[test]
    fn set_signature_correct_size() {
        let mut att = BuildAttestation::new(
            sample_hash(1),
            sample_hash(2),
            String::from("nightly"),
            1_000,
        );
        let sig = [0x42u8; ML_DSA_65_SIGNATURE_SIZE];
        assert_eq!(att.set_signature(&sig), Ok(()));
        assert!(att.is_signed);
        assert_eq!(att.signature[0], 0x42);
    }

    #[test]
    fn set_signature_wrong_size_rejected() {
        let mut att = BuildAttestation::new(
            sample_hash(1),
            sample_hash(2),
            String::from("nightly"),
            1_000,
        );
        let sig = [0x42u8; 100];
        assert_eq!(
            att.set_signature(&sig),
            Err(AttestationError::InvalidSignatureSize)
        );
        assert!(!att.is_signed);
    }

    #[test]
    fn validate_complete_attestation() {
        let att = BuildAttestation::new(
            sample_hash(1),
            sample_hash(2),
            String::from("nightly-2026-02-01"),
            1_000_000,
        );
        assert!(att.validate().is_ok());
    }

    #[test]
    fn validate_missing_binary_hash() {
        let att = BuildAttestation::new(
            [0u8; SHA256_HASH_SIZE],
            sample_hash(2),
            String::from("nightly"),
            1_000,
        );
        assert_eq!(att.validate(), Err(AttestationError::MissingBinaryHash));
    }

    #[test]
    fn validate_missing_sbom_hash() {
        let att = BuildAttestation::new(
            sample_hash(1),
            [0u8; SHA256_HASH_SIZE],
            String::from("nightly"),
            1_000,
        );
        assert_eq!(att.validate(), Err(AttestationError::MissingSbomHash));
    }

    #[test]
    fn validate_missing_toolchain() {
        let att = BuildAttestation::new(sample_hash(1), sample_hash(2), String::new(), 1_000);
        assert_eq!(
            att.validate(),
            Err(AttestationError::MissingToolchainVersion)
        );
    }

    #[test]
    fn validate_missing_timestamp() {
        let att = BuildAttestation::new(sample_hash(1), sample_hash(2), String::from("nightly"), 0);
        assert_eq!(att.validate(), Err(AttestationError::MissingTimestamp));
    }

    #[test]
    fn reproducible_build_match() {
        let h1 = sample_hash(42);
        let h2 = sample_hash(42);
        assert_eq!(
            verify_reproducible_build(&h1, &h2),
            ReproducibleBuildResult::Match
        );
    }

    #[test]
    fn reproducible_build_mismatch() {
        let h1 = sample_hash(42);
        let h2 = sample_hash(43);
        assert_eq!(
            verify_reproducible_build(&h1, &h2),
            ReproducibleBuildResult::Mismatch
        );
    }

    #[test]
    fn reproducible_build_single_bit_diff() {
        let h1 = sample_hash(42);
        let mut h2 = sample_hash(42);
        h2[31] ^= 0x01; // flip one bit
        assert_eq!(
            verify_reproducible_build(&h1, &h2),
            ReproducibleBuildResult::Mismatch
        );
    }
}
