// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Audit batches and build records in the product build: bytes that nobody
//! checked are not taken as a signature. These tests use the library as
//! another crate does, so the stand-ins of the unit tests are not present.

use smallaios_security::audit::batch_signing::{
    BatchSigningError, BatchSigningQueue, SignedAuditBatch, ML_DSA_65_SIG_SIZE,
};
use smallaios_security::audit::integrity::IntegrityChain;
use smallaios_security::supply_chain::attestation::{AttestationError, BuildAttestation};

#[test]
fn audit_batch_is_never_marked_as_signed() {
    let batch = IntegrityChain::new().seal_batch(Vec::new());
    let mut signed = SignedAuditBatch::new(batch);
    assert_eq!(
        signed.set_signature(&[0x42; ML_DSA_65_SIG_SIZE], [1; 16]),
        Err(BatchSigningError::SigningUnsupported)
    );
    assert!(!signed.is_signed());
    assert!(signed.signature.iter().all(|b| *b == 0));
}

#[test]
fn refused_batch_stays_in_the_queue() {
    let mut queue = BatchSigningQueue::new();
    let batch = IntegrityChain::new().seal_batch(Vec::new());
    queue.enqueue(batch).unwrap();
    assert!(matches!(
        queue.sign_next(&[0x42; ML_DSA_65_SIG_SIZE], [1; 16]),
        Err(BatchSigningError::SigningUnsupported)
    ));
    assert_eq!(queue.pending_count(), 1);
    assert_eq!(queue.total_signed(), 0);
    assert_eq!(queue.total_failures(), 1);
}

#[test]
fn build_record_is_never_marked_as_signed() {
    let mut record = BuildAttestation::new([1; 32], [2; 32], String::from("nightly"), 1);
    assert_eq!(
        record.set_signature(&[0x42; ML_DSA_65_SIG_SIZE]),
        Err(AttestationError::SigningUnsupported)
    );
    assert!(!record.is_signed());
}
