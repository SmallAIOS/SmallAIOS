// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Boundary tests independent of the captured server responses.

use smallaios_audit_export::immudb::schema::{InclusionProof, LinearAdvanceProof};
use smallaios_audit_export::immudb::verify::{
    merkle_branch, merkle_leaf, verify_linear, verify_linear_advance_proof, VerifyError,
};
use smallaios_security::sha2::sha256;

fn next(id: u64, previous: &[u8; 32], inner: &[u8; 32]) -> [u8; 32] {
    let mut bytes = id.to_be_bytes().to_vec();
    bytes.extend_from_slice(previous);
    bytes.extend_from_slice(inner);
    sha256(&bytes)
}

#[test]
fn linear_identity_and_last_possible_transaction_do_not_overflow() {
    let source = sha256(b"source");
    let inner = sha256(b"inner");
    for id in [1, 2, u64::MAX] {
        assert_eq!(
            verify_linear(id, id, &source, &[source.to_vec()], &source),
            Ok(())
        );
    }
    let target = next(u64::MAX, &source, &inner);
    assert_eq!(
        verify_linear(
            u64::MAX - 1,
            u64::MAX,
            &source,
            &[source.to_vec(), inner.to_vec()],
            &target
        ),
        Ok(())
    );
}

#[test]
fn linear_impossible_ranges_and_unbounded_claims_fail_without_allocation() {
    let hash = sha256(b"state");
    for (source, target) in [(0, 0), (0, 1), (2, 1), (u64::MAX, 1), (1, u64::MAX)] {
        assert_eq!(
            verify_linear(source, target, &hash, &[hash.to_vec()], &hash),
            Err(VerifyError::Malformed)
        );
    }
    assert_eq!(
        verify_linear(1, 1, &hash, &[], &hash),
        Err(VerifyError::Malformed)
    );
}

#[test]
fn advance_empty_ranges_reject_unused_fields() {
    let hash = sha256(b"state");
    for (start, end, size) in [
        (0, 0, 0),
        (0, 1, 1),
        (8, 8, 8),
        (u64::MAX - 1, u64::MAX, u64::MAX),
    ] {
        assert_eq!(
            verify_linear_advance_proof(None, start, end, &hash, &hash, size),
            Ok(())
        );
        assert_eq!(
            verify_linear_advance_proof(
                Some(&LinearAdvanceProof::default()),
                start,
                end,
                &hash,
                &hash,
                size
            ),
            Ok(())
        );
        for proof in [
            LinearAdvanceProof {
                linear_proof_terms: vec![hash.to_vec()],
                ..Default::default()
            },
            LinearAdvanceProof {
                inclusion_proofs: vec![InclusionProof::default()],
                ..Default::default()
            },
        ] {
            assert_eq!(
                verify_linear_advance_proof(Some(&proof), start, end, &hash, &hash, size),
                Err(VerifyError::Malformed)
            );
        }
    }
    for (start, end, size) in [(2, 1, 2), (0, 2, 1)] {
        assert_eq!(
            verify_linear_advance_proof(None, start, end, &hash, &hash, size),
            Err(VerifyError::Malformed)
        );
    }
}

#[test]
fn advance_binds_every_interior_leaf_and_the_authenticated_endpoint() {
    let first = sha256(b"first state");
    let inner = sha256(b"second inner hash");
    let second = next(2, &first, &inner);
    let root = merkle_branch(&merkle_leaf(&first), &merkle_leaf(&second));
    let mut proof = LinearAdvanceProof {
        linear_proof_terms: vec![first.to_vec(), inner.to_vec()],
        inclusion_proofs: vec![InclusionProof {
            leaf: 0,
            width: 0,
            terms: vec![merkle_leaf(&second).to_vec()],
        }],
    };
    let check = |proof: Option<&LinearAdvanceProof>| {
        verify_linear_advance_proof(proof, 0, 2, &second, &root, 2)
    };
    assert_eq!(check(None), Err(VerifyError::MissingField));
    assert_eq!(check(Some(&proof)), Ok(()));
    // Both omitted and accurate explicit metadata are valid, but never
    // allow a server-selected index to override the expected context.
    proof.inclusion_proofs[0].width = 2;
    assert_eq!(check(Some(&proof)), Ok(()));
    proof.inclusion_proofs[0].leaf = 1;
    assert_eq!(check(Some(&proof)), Err(VerifyError::Malformed));
    proof.inclusion_proofs[0].leaf = 0;
    proof.inclusion_proofs[0].width = 3;
    assert_eq!(check(Some(&proof)), Err(VerifyError::Malformed));
    proof.inclusion_proofs[0].width = -1;
    assert_eq!(check(Some(&proof)), Err(VerifyError::Malformed));
    proof.inclusion_proofs[0].width = 0;
    proof.linear_proof_terms[1][0] ^= 1;
    assert_eq!(check(Some(&proof)), Err(VerifyError::Mismatch));
}
