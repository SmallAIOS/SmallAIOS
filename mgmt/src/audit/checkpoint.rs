// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Interface for signed audit checkpoints (`audit.signed_checkpoints`).
//!
//! **No signer exists yet**, so no checkpoint is ever written and the
//! configuration refuses `audit.signed_checkpoints = true`. The traits are
//! here for a signer that signs every Nth chain head, so that a reader
//! outside the machine can detect tampering.

extern crate alloc;
use alloc::vec::Vec;

/// Signs a 32-byte chain head.
pub trait CheckpointSigner {
    /// Sign the chain head. Returns the raw signature bytes (≤ 4096
    /// for ML-DSA-65).
    fn sign(&self, chain_head: &[u8; 32]) -> Result<Vec<u8>, CheckpointError>;
}

/// Verifies a checkpoint signature; symmetric with [`CheckpointSigner`].
pub trait CheckpointVerifier {
    fn verify(&self, chain_head: &[u8; 32], signature: &[u8]) -> Result<(), CheckpointError>;
}

/// Stands for "there is no signer": refuses every request. A ring whose
/// checkpoint interval is 0 never asks.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopSigner;

impl CheckpointSigner for NoopSigner {
    fn sign(&self, _chain_head: &[u8; 32]) -> Result<Vec<u8>, CheckpointError> {
        Err(CheckpointError::SignerUnavailable)
    }
}

/// Errors raised by the checkpoint subsystem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointError {
    /// Signing key is not loaded or not available.
    SignerUnavailable,
    /// Signature verification failed.
    SignatureInvalid,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noop_signer_refuses() {
        assert_eq!(
            NoopSigner.sign(&[0u8; 32]),
            Err(CheckpointError::SignerUnavailable)
        );
    }
}
