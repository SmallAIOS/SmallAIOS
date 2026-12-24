// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! A newly indexed transaction must belong to the previously trusted
//! linear history, including when indexing catches up only partway.

use smallaios_audit_export::immudb::consistency::{
    verify_dual_proof, verify_dual_proof_with_linear_bridge,
};
use smallaios_audit_export::immudb::schema::{
    DualProof, InclusionProof, LinearAdvanceProof, LinearProof, TxHeader,
};
use smallaios_audit_export::immudb::verify::{
    merkle_branch, merkle_leaf, recompute_alh, VerifyError,
};
use smallaios_security::sha2::{sha256, Sha256};

type Digest = [u8; 32];

fn header(id: u64, previous: &Digest, tree_size: u64, tree_root: &Digest) -> TxHeader {
    TxHeader {
        id,
        prev_alh: previous.to_vec(),
        ts: 1_700_000_000 + id as i64,
        nentries: 1,
        e_h: merkle_leaf(&sha256(&id.to_be_bytes())).to_vec(),
        bl_tx_id: tree_size,
        bl_root: tree_root.to_vec(),
        version: 1,
        metadata: None,
    }
}

// Independent serialization of a metadata-free v1 inner hash. This is
// proof data, separate from the ALHs authenticated by the caller.
fn inner_hash(header: &TxHeader) -> Digest {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&header.ts.to_be_bytes());
    bytes.extend_from_slice(&1u16.to_be_bytes());
    bytes.extend_from_slice(&0u16.to_be_bytes());
    bytes.extend_from_slice(&(header.nentries as u32).to_be_bytes());
    bytes.extend_from_slice(&header.e_h);
    bytes.extend_from_slice(&header.bl_tx_id.to_be_bytes());
    bytes.extend_from_slice(&header.bl_root);
    sha256(&bytes)
}

fn advance(id: u64, previous: &Digest, inner: &Digest) -> Digest {
    let mut hash = Sha256::new();
    hash.update(&id.to_be_bytes());
    hash.update(previous);
    hash.update(inner);
    hash.finalize()
}

fn partial_catchup(
    source_id: u64,
    tree_size: u64,
    fork: bool,
) -> (DualProof, Digest, Digest, LinearProof) {
    assert!(source_id >= tree_size && matches!(tree_size, 1..=3));
    assert!(source_id >= 2 && (tree_size != 1 || !fork));

    // Trusted history has a binary tree stalled at transaction 1. Its
    // remaining transactions are committed through the linear chain.
    let genesis = header(1, &sha256(&[]), 0, &[0; 32]);
    let genesis_alh = recompute_alh(&genesis).unwrap();
    let old_root = merkle_leaf(&genesis_alh);
    let mut headers = vec![genesis];
    let mut alhs = vec![genesis_alh];
    for id in 2..=source_id {
        let next = header(id, alhs.last().unwrap(), 1, &old_root);
        alhs.push(recompute_alh(&next).unwrap());
        headers.push(next);
    }
    let source_alh = *alhs.last().unwrap();

    // Build the newly indexed prefix. The malicious variant forks at
    // transaction 2 while retaining the common, previously indexed tx1.
    let mut tx2 = headers[1].clone();
    if fork {
        tx2.e_h[0] ^= 1;
    }
    let indexed_tx2 = recompute_alh(&tx2).unwrap();
    assert_eq!(indexed_tx2 == alhs[1], !fork);
    let leaf2 = merkle_leaf(&indexed_tx2);
    let first_pair = merkle_branch(&old_root, &leaf2);
    let (new_root, tree_end, consistency, last_inclusion, linear_advance) = if tree_size == 1 {
        (old_root, genesis_alh, Vec::new(), Vec::new(), None)
    } else if tree_size == 2 {
        (
            first_pair,
            indexed_tx2,
            vec![old_root.to_vec(), leaf2.to_vec()],
            vec![old_root.to_vec()],
            None,
        )
    } else {
        // This alternative chain is internally valid, so checking its
        // own inclusion and linear-advance sections does not detect a
        // fork unless their endpoint is also bound to trusted history.
        let inner3 = inner_hash(&headers[2]);
        let indexed_tx3 = advance(3, &indexed_tx2, &inner3);
        assert_eq!(indexed_tx3 == alhs[2], !fork);
        let leaf3 = merkle_leaf(&indexed_tx3);
        (
            merkle_branch(&first_pair, &leaf3),
            indexed_tx3,
            vec![old_root.to_vec(), leaf2.to_vec(), leaf3.to_vec()],
            vec![first_pair.to_vec()],
            Some(LinearAdvanceProof {
                linear_proof_terms: vec![indexed_tx2.to_vec(), inner3.to_vec()],
                inclusion_proofs: vec![InclusionProof {
                    leaf: 0,
                    width: 0,
                    terms: vec![old_root.to_vec(), leaf3.to_vec()],
                }],
            }),
        )
    };

    // The target remains on the trusted linear chain while claiming
    // the alternative prefix in its signed binary-tree root.
    let target = header(source_id + 1, &source_alh, tree_size, &new_root);
    let target_alh = recompute_alh(&target).unwrap();
    let target_inner = inner_hash(&target);
    assert_eq!(advance(target.id, &source_alh, &target_inner), target_alh);
    let mut bridge_terms = vec![alhs[tree_size as usize - 1].to_vec()];
    bridge_terms.extend(
        headers[tree_size as usize..]
            .iter()
            .map(|h| inner_hash(h).to_vec()),
    );
    let bridge = LinearProof {
        source_tx_id: tree_size,
        target_tx_id: source_id,
        terms: bridge_terms,
    };
    let proof = DualProof {
        source_tx_header: Some(headers.pop().unwrap()),
        target_tx_header: Some(target),
        consistency_proof: consistency,
        target_bl_tx_alh: tree_end.to_vec(),
        last_inclusion_proof: last_inclusion,
        linear_proof: Some(LinearProof {
            source_tx_id: source_id,
            target_tx_id: source_id + 1,
            terms: vec![source_alh.to_vec(), target_inner.to_vec()],
        }),
        linear_advance_proof: linear_advance,
        ..DualProof::default()
    };
    (proof, source_alh, target_alh, bridge)
}

#[test]
fn honest_partial_catchup_preserves_the_trusted_history() {
    // Direct predecessor and exact source catches need no extra proof.
    for (source, tree_size) in [(2, 2), (3, 2), (3, 3), (4, 3)] {
        let (proof, old, new, _) = partial_catchup(source, tree_size, false);
        assert_eq!(
            verify_dual_proof(&proof, source, source + 1, &old, &new),
            Ok(())
        );
    }
}

#[test]
fn newly_indexed_last_transaction_must_match_the_trusted_previous_alh() {
    let (proof, old, new, _) = partial_catchup(3, 2, true);
    assert!(verify_dual_proof(&proof, 3, 4, &old, &new).is_err());
}

#[test]
fn partial_catchup_must_bridge_the_remaining_unindexed_trusted_tail() {
    let (proof, old, new, bridge) = partial_catchup(4, 2, true);
    assert!(verify_dual_proof(&proof, 4, 5, &old, &new).is_err());
    assert_eq!(
        verify_dual_proof_with_linear_bridge(&proof, 4, 5, &old, &new, Some(&bridge)),
        Err(VerifyError::Mismatch),
    );

    // Matching the forged tree endpoint cannot repair the other end:
    // advancing that fork must still fail to reach the trusted source.
    let mut forged_bridge = bridge;
    forged_bridge.terms[0] = proof.target_bl_tx_alh.clone();
    assert_eq!(
        verify_dual_proof_with_linear_bridge(&proof, 4, 5, &old, &new, Some(&forged_bridge)),
        Err(VerifyError::Mismatch),
    );
}

#[test]
fn self_consistent_advance_proof_cannot_replace_the_trusted_history() {
    let (proof, old, new, _) = partial_catchup(4, 3, true);
    assert!(verify_dual_proof(&proof, 4, 5, &old, &new).is_err());
}

#[test]
fn wider_partial_catchup_requires_and_accepts_a_bridge_to_trusted_source() {
    for (source, tree_size) in [(4, 2), (5, 2), (5, 3), (7, 3)] {
        let (proof, old, new, bridge) = partial_catchup(source, tree_size, false);
        assert_eq!(
            verify_dual_proof(&proof, source, source + 1, &old, &new),
            Err(VerifyError::MissingLinearBridge),
        );
        assert_eq!(
            verify_dual_proof_with_linear_bridge(&proof, source, source + 1, &old, &new, None),
            Err(VerifyError::MissingLinearBridge),
        );
        assert_eq!(
            verify_dual_proof_with_linear_bridge(
                &proof,
                source,
                source + 1,
                &old,
                &new,
                Some(&bridge),
            ),
            Ok(()),
        );
    }
}

#[test]
fn unchanged_tree_needs_no_supplemental_bridge() {
    let (proof, old, new, _) = partial_catchup(4, 1, false);
    assert_eq!(verify_dual_proof(&proof, 4, 5, &old, &new), Ok(()));
    assert_eq!(
        verify_dual_proof_with_linear_bridge(&proof, 4, 5, &old, &new, None),
        Ok(()),
    );
}

#[test]
fn extraneous_bridges_are_rejected_even_when_internally_valid() {
    for (source, tree_size) in [(2, 2), (3, 2), (4, 3), (4, 1)] {
        let (proof, old, new, bridge) = partial_catchup(source, tree_size, false);
        assert_eq!(
            verify_dual_proof_with_linear_bridge(
                &proof,
                source,
                source + 1,
                &old,
                &new,
                Some(&bridge),
            ),
            Err(VerifyError::Malformed),
        );
    }
}

#[test]
fn supplemental_bridge_ids_must_match_both_expected_endpoints() {
    let (proof, old, new, bridge) = partial_catchup(4, 2, false);
    for (source, target) in [(0, 4), (1, 4), (3, 4), (2, 3), (2, 5), (2, u64::MAX)] {
        let mut wrong = bridge.clone();
        wrong.source_tx_id = source;
        wrong.target_tx_id = target;
        assert_eq!(
            verify_dual_proof_with_linear_bridge(&proof, 4, 5, &old, &new, Some(&wrong)),
            Err(VerifyError::Mismatch),
        );
    }
}

#[test]
fn supplemental_bridge_commits_every_digest_and_term_order() {
    let (proof, old, new, bridge) = partial_catchup(5, 2, false);
    for index in 0..bridge.terms.len() {
        let mut wrong = bridge.clone();
        wrong.terms[index][0] ^= 1;
        assert_eq!(
            verify_dual_proof_with_linear_bridge(&proof, 5, 6, &old, &new, Some(&wrong)),
            Err(VerifyError::Mismatch),
        );
        if index + 1 < bridge.terms.len() {
            let mut reordered = bridge.clone();
            reordered.terms.swap(index, index + 1);
            assert_eq!(
                verify_dual_proof_with_linear_bridge(&proof, 5, 6, &old, &new, Some(&reordered)),
                Err(VerifyError::Mismatch),
            );
        }
    }
}

#[test]
fn supplemental_bridge_rejects_missing_and_extra_terms() {
    let (proof, old, new, bridge) = partial_catchup(4, 2, false);
    let mut empty = bridge.clone();
    empty.terms.clear();
    let mut truncated = bridge.clone();
    truncated.terms.pop();
    let mut extra = bridge.clone();
    extra.terms.push([0; 32].to_vec());
    for malformed in [empty, truncated, extra] {
        assert_eq!(
            verify_dual_proof_with_linear_bridge(&proof, 4, 5, &old, &new, Some(&malformed)),
            Err(VerifyError::Malformed),
        );
    }
}

#[test]
fn supplemental_bridge_requires_exact_digest_lengths() {
    let (proof, old, new, bridge) = partial_catchup(4, 2, false);
    for index in 0..bridge.terms.len() {
        for length in [0, 1, 31, 33, 64] {
            let mut wrong = bridge.clone();
            wrong.terms[index] = vec![0; length];
            assert_eq!(
                verify_dual_proof_with_linear_bridge(&proof, 4, 5, &old, &new, Some(&wrong)),
                Err(VerifyError::Malformed),
            );
        }
    }
}
