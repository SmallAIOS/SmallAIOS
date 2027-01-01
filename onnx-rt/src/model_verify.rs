// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! What is known about the signature of an ONNX model at load time.
//!
//! **No model signature is checked yet.** The signature functions exist
//! in `security::crypto::verify`, but nothing parses the signature block
//! or supplies a trusted key here. So this module never reports
//! [`ModelVerifyResult::Verified`]:
//!
//! - a model that carries signature data is refused, because nobody can
//!   tell whether it was changed;
//! - an unsigned model makes no claim. The `verified-boot` feature applies
//!   a policy to it, and the caller of
//!   [`load_model`](crate::session::load_model) is told that it is not
//!   verified.

use alloc::string::String;
use core::fmt;
#[cfg(feature = "verified-boot")]
use smallaios_security::crypto::sha3::{sha3_256, Sha3_256Digest, SHA3_256_DIGEST_LEN};
#[cfg(feature = "verified-boot")]
use smallaios_security::crypto::verify::VerificationPolicy;

use crate::session::SessionError;

/// Result of model signature verification.
///
/// Its [`Display`](fmt::Display) form is for logs and model listings and
/// starts with "not verified" for everything except `Verified`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelVerifyResult {
    /// Model signature verified successfully.
    Verified,
    /// Model has no signature block.
    Unsigned,
    /// Model signature verification failed (tampered).
    Tampered,
    /// Model signature is present but key is untrusted.
    UntrustedKey,
    /// The model carries signature data that this build cannot check. Such a
    /// model is refused; callers use this value to say so.
    Uncheckable,
    /// Verification was skipped (policy = Disabled).
    Skipped,
    /// Nothing looked for a signature: the build lacks `verified-boot`, or
    /// the model format has no signature.
    NotChecked,
}

impl ModelVerifyResult {
    /// `true` only if a signature was checked and found valid.
    pub fn is_verified(&self) -> bool {
        matches!(self, Self::Verified)
    }
}

impl fmt::Display for ModelVerifyResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Verified => "verified",
            Self::Unsigned => "not verified: the model has no signature",
            Self::Tampered => "not verified: the signature does not match",
            Self::UntrustedKey => "not verified: signed with an untrusted key",
            Self::Uncheckable => "not verified: refused, its signature cannot be checked",
            Self::Skipped => "not verified: the check is switched off",
            Self::NotChecked => "not verified: no signature check was made",
        })
    }
}

/// Magic bytes at the end of a model indicating a SmallAIOS signature block.
const MODEL_SIG_TRAILER_MAGIC: [u8; 8] = *b"SAIOSMDL";

/// Check if model data contains a signature trailer.
///
/// The signature trailer is appended after the ONNX protobuf data:
/// `[ONNX protobuf data] [signature block] [SAIOSMDL magic (8 bytes)]`
pub fn has_signature_trailer(data: &[u8]) -> bool {
    if data.len() < 8 {
        return false;
    }
    data[data.len() - 8..] == MODEL_SIG_TRAILER_MAGIC
}

/// Refuse a model that carries signature data nobody can check.
pub(crate) fn refuse_uncheckable_signature(data: &[u8]) -> Result<(), SessionError> {
    if has_signature_trailer(data) {
        return Err(SessionError::ModelLoadFailed(String::from(
            "the model carries a signature, and checking model signatures is not supported",
        )));
    }
    Ok(())
}

/// Verify a model's integrity by computing its SHA-3-256 hash.
///
/// Returns the hash of the model data (excluding any signature trailer).
#[cfg(feature = "verified-boot")]
pub fn hash_model_data(data: &[u8]) -> Sha3_256Digest {
    if has_signature_trailer(data) {
        // Hash only the protobuf portion, not the signature trailer
        // Trailer format: [sig_block_len: 4 bytes LE] [sig_block] [magic: 8 bytes]
        // For now, hash up to the magic trailer marker
        let model_end = data.len() - 8;
        sha3_256(&data[..model_end])
    } else {
        sha3_256(data)
    }
}

/// Verify model data against the verification policy.
///
/// This is the main entry point called from `load_model`.
///
/// # Policy behavior
/// - **Enforce**: every model is rejected, since none can be verified yet.
/// - **WarnOnly**: unsigned models are allowed and reported as `Unsigned`;
///   a model with signature data is rejected.
/// - **Disabled**: no check is made, and the result is `Skipped`.
///
/// # Returns
/// - `Ok(ModelVerifyResult)` indicating what happened, never `Verified`
/// - `Err(SessionError)` if the model must be rejected
#[cfg(feature = "verified-boot")]
pub fn verify_model_data(
    data: &[u8],
    policy: VerificationPolicy,
) -> Result<ModelVerifyResult, SessionError> {
    if !policy.should_verify() {
        return Ok(ModelVerifyResult::Skipped);
    }

    refuse_uncheckable_signature(data)?;

    if policy.should_reject() {
        Err(SessionError::ModelLoadFailed(String::from(
            "model signature verification failed: unsigned model rejected (policy: Enforce)",
        )))
    } else {
        Ok(ModelVerifyResult::Unsigned)
    }
}

/// Check if model data has been tampered with by comparing hashes.
///
/// Always rejects regardless of policy.
#[cfg(feature = "verified-boot")]
pub fn check_model_integrity(
    data: &[u8],
    expected_hash: &[u8; SHA3_256_DIGEST_LEN],
) -> Result<(), SessionError> {
    let computed = hash_model_data(data);
    if computed.as_bytes() == expected_hash {
        Ok(())
    } else {
        Err(SessionError::ModelLoadFailed(String::from(
            "model integrity check failed: hash mismatch (possible tampering)",
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    #[test]
    fn everything_but_verified_reads_not_verified() {
        assert_eq!(ModelVerifyResult::Verified.to_string(), "verified");
        assert!(ModelVerifyResult::Verified.is_verified());
        for r in [
            ModelVerifyResult::Unsigned,
            ModelVerifyResult::Tampered,
            ModelVerifyResult::UntrustedKey,
            ModelVerifyResult::Skipped,
            ModelVerifyResult::NotChecked,
        ] {
            assert!(r.to_string().starts_with("not verified: "), "{r:?}");
            assert!(!r.is_verified());
        }
    }

    #[test]
    fn has_signature_trailer_present() {
        let mut data = b"fake onnx protobuf data".to_vec();
        data.extend_from_slice(&MODEL_SIG_TRAILER_MAGIC);
        assert!(has_signature_trailer(&data));
    }

    #[test]
    fn has_signature_trailer_absent() {
        let data = b"fake onnx protobuf data without sig";
        assert!(!has_signature_trailer(data));
    }

    #[test]
    fn has_signature_trailer_too_short() {
        let data = b"short";
        assert!(!has_signature_trailer(data));
    }
}

#[cfg(all(test, feature = "verified-boot"))]
mod policy_tests {
    use super::*;

    #[test]
    fn hash_model_data_without_trailer() {
        let data = b"model bytes";
        let hash = hash_model_data(data);
        let expected = sha3_256(data);
        assert_eq!(hash, expected);
    }

    #[test]
    fn hash_model_data_with_trailer() {
        let model_bytes = b"model bytes";
        let mut data = model_bytes.to_vec();
        data.extend_from_slice(&MODEL_SIG_TRAILER_MAGIC);

        let hash = hash_model_data(&data);
        // Should hash only "model bytes", not the trailer
        let expected = sha3_256(model_bytes);
        assert_eq!(hash, expected);
    }

    #[test]
    fn verify_disabled_skips_check() {
        let data = b"any model data";
        let result = verify_model_data(data, VerificationPolicy::Disabled).unwrap();
        assert_eq!(result, ModelVerifyResult::Skipped);
    }

    #[test]
    fn verify_unsigned_in_enforce_rejected() {
        let data = b"unsigned model data";
        let result = verify_model_data(data, VerificationPolicy::Enforce);
        assert!(result.is_err());
    }

    #[test]
    fn verify_unsigned_in_warn_allowed() {
        let data = b"unsigned model data";
        let result = verify_model_data(data, VerificationPolicy::WarnOnly).unwrap();
        assert_eq!(result, ModelVerifyResult::Unsigned);
    }

    #[test]
    fn uncheckable_signature_refused_unless_disabled() {
        let mut data = b"signed model data".to_vec();
        data.extend_from_slice(&MODEL_SIG_TRAILER_MAGIC);
        for policy in [VerificationPolicy::Enforce, VerificationPolicy::WarnOnly] {
            match verify_model_data(&data, policy) {
                Err(SessionError::ModelLoadFailed(reason)) => {
                    assert!(reason.contains("not supported"), "{reason}")
                }
                other => panic!("{policy:?}: expected a refusal, got {other:?}"),
            }
        }
        assert_eq!(
            verify_model_data(&data, VerificationPolicy::Disabled),
            Ok(ModelVerifyResult::Skipped)
        );
    }

    #[test]
    fn check_integrity_matching_hash() {
        let data = b"model data";
        let hash = hash_model_data(data);
        let mut hash_bytes = [0u8; SHA3_256_DIGEST_LEN];
        hash_bytes.copy_from_slice(hash.as_bytes());
        assert!(check_model_integrity(data, &hash_bytes).is_ok());
    }

    #[test]
    fn check_integrity_mismatched_hash() {
        let data = b"model data";
        let wrong_hash = [0xFFu8; SHA3_256_DIGEST_LEN];
        let result = check_model_integrity(data, &wrong_hash);
        assert!(result.is_err());
    }
}
