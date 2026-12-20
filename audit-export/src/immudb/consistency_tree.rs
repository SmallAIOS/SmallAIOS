// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Append-only Merkle consistency verification for immudb's binary tree.
//!
//! The proof shares subtree commitments between two trees, establishing
//! that the smaller tree is the exact prefix of the larger one. Immudb
//! includes the initial subtree hash in the proof even when the smaller
//! tree's size is a power of two; that seed must not be omitted as it may
//! be in other RFC 6962 proof encodings.

use super::verify::{merkle_branch, VerifyError};
use alloc::vec::Vec;

/// Verify a consistency proof against both independently supplied roots.
///
/// Sizes count leaves. A zero-sized source is unsupported. Equal-sized
/// trees require equal roots and either no terms or a seed followed by
/// left siblings that reconstruct that root, with at most 65 terms.
/// Growth requires the explicit seed followed by exactly the
/// subtree hashes needed to reach both roots. Each hash must be 32 bytes.
/// Callers must bind the sizes to their corresponding roots in verified
/// transaction headers: an opaque subtree hash does not reveal its size.
///
/// Cursor shifts bound traversal to at most 64 sibling terms regardless
/// of peer-supplied sizes or proof length. No tree-sized allocation or
/// arithmetic that can overflow at `u64::MAX` is needed.
pub(super) fn verify_consistency(
    source_size: u64,
    target_size: u64,
    source_root: &[u8; 32],
    target_root: &[u8; 32],
    terms: &[Vec<u8>],
) -> Result<(), VerifyError> {
    if source_size == 0 || source_size > target_size {
        return Err(VerifyError::Malformed);
    }
    if source_size == target_size {
        // The pinned server may supply the right-edge path even for
        // equal-sized trees. Authenticate every supplied term instead
        // of discarding this alternate encoding. Equal authenticated
        // roots already establish consistency; no growth is claimed.
        if terms.len() > 65 {
            return Err(VerifyError::Malformed);
        }
        if let Some((seed, siblings)) = terms.split_first() {
            let mut root: [u8; 32] = seed
                .as_slice()
                .try_into()
                .map_err(|_| VerifyError::Malformed)?;
            for term in siblings {
                let sibling: [u8; 32] = term
                    .as_slice()
                    .try_into()
                    .map_err(|_| VerifyError::Malformed)?;
                root = merkle_branch(&sibling, &root);
            }
            if &root != source_root {
                return Err(VerifyError::Mismatch);
            }
        }
        return if source_root == target_root {
            Ok(())
        } else {
            Err(VerifyError::Mismatch)
        };
    }

    let seed: [u8; 32] = terms
        .first()
        .ok_or(VerifyError::Malformed)?
        .as_slice()
        .try_into()
        .map_err(|_| VerifyError::Malformed)?;
    let mut old_hash = seed;
    let mut new_hash = seed;
    let mut old_cursor = source_size - 1;
    let mut new_cursor = target_size - 1;

    // A completed subtree at the old right edge is already committed by
    // the seed. Skip its internal levels before consuming sibling terms.
    while old_cursor & 1 != 0 {
        old_cursor >>= 1;
        new_cursor >>= 1;
    }
    for term in &terms[1..] {
        if new_cursor == 0 {
            return Err(VerifyError::Malformed);
        }
        let sibling: [u8; 32] = term
            .as_slice()
            .try_into()
            .map_err(|_| VerifyError::Malformed)?;
        if old_cursor & 1 != 0 || old_cursor == new_cursor {
            // Both trees share this subtree to the left of their
            // boundary. Its commitment contributes to both roots.
            old_hash = merkle_branch(&sibling, &old_hash);
            new_hash = merkle_branch(&sibling, &new_hash);
            // Unpaired nodes on the old right edge are promoted with
            // no sibling hash, including consecutive sparse levels.
            while old_cursor != 0 && old_cursor & 1 == 0 {
                old_cursor >>= 1;
                new_cursor >>= 1;
            }
        } else {
            // This subtree exists only in the larger tree.
            new_hash = merkle_branch(&new_hash, &sibling);
        }
        old_cursor >>= 1;
        new_cursor >>= 1;
    }
    if old_cursor != 0 || new_cursor != 0 {
        return Err(VerifyError::Malformed);
    }
    if &old_hash != source_root || &new_hash != target_root {
        return Err(VerifyError::Mismatch);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::immudb::verify::merkle_leaf;

    // The reference construction recurses over complete left subtrees,
    // independently of the verifier's two bit cursors. Its proof always
    // includes the root of the first subtree shared by both trees.
    fn split(size: u64) -> u64 {
        assert!(size > 1);
        1u64 << (63 - (size - 1).leading_zeros())
    }

    fn root(leaves: &[[u8; 32]]) -> [u8; 32] {
        if leaves.len() == 1 {
            return leaves[0];
        }
        let boundary = split(leaves.len() as u64) as usize;
        merkle_branch(&root(&leaves[..boundary]), &root(&leaves[boundary..]))
    }

    fn proof(source: usize, leaves: &[[u8; 32]]) -> Vec<Vec<u8>> {
        if source == leaves.len() {
            return alloc::vec![root(leaves).to_vec()];
        }
        let boundary = split(leaves.len() as u64) as usize;
        if source <= boundary {
            let mut terms = proof(source, &leaves[..boundary]);
            terms.push(root(&leaves[boundary..]).to_vec());
            terms
        } else {
            let mut terms = proof(source - boundary, &leaves[boundary..]);
            terms.push(root(&leaves[..boundary]).to_vec());
            terms
        }
    }

    #[test]
    fn every_prefix_of_balanced_and_sparse_trees_verifies() {
        let leaves: Vec<_> = (0..129u64)
            .map(|index| merkle_leaf(&index.to_be_bytes()))
            .collect();
        for target in (1..=65).chain([127, 128, 129]) {
            let target_root = root(&leaves[..target]);
            for source in 1..=target {
                let source_root = root(&leaves[..source]);
                let terms = proof(source, &leaves[..target]);
                assert_eq!(
                    verify_consistency(
                        source as u64,
                        target as u64,
                        &source_root,
                        &target_root,
                        &terms,
                    ),
                    Ok(()),
                    "prefix {source} of tree {target}",
                );
            }
        }
    }

    #[test]
    fn power_of_two_source_requires_explicit_seed() {
        let leaves: Vec<_> = (0..17u8).map(|index| merkle_leaf(&[index])).collect();
        let target_root = root(&leaves);
        for source in [1, 2, 4, 8, 16] {
            let source_root = root(&leaves[..source]);
            let terms = proof(source, &leaves);
            assert_eq!(terms[0], source_root);
            assert!(verify_consistency(
                source as u64,
                leaves.len() as u64,
                &source_root,
                &target_root,
                &terms[1..],
            )
            .is_err());
        }
    }

    #[test]
    fn changed_dropped_extra_and_reordered_terms_are_rejected() {
        let leaves: Vec<_> = (0..33u8).map(|index| merkle_leaf(&[index])).collect();
        for target in 2..=leaves.len() {
            let target_root = root(&leaves[..target]);
            for source in 1..target {
                let source_root = root(&leaves[..source]);
                let terms = proof(source, &leaves[..target]);
                let check = |candidate: &[Vec<u8>]| {
                    verify_consistency(
                        source as u64,
                        target as u64,
                        &source_root,
                        &target_root,
                        candidate,
                    )
                };
                for index in 0..terms.len() {
                    let mut changed = terms.clone();
                    changed[index][0] ^= 1;
                    assert_eq!(check(&changed), Err(VerifyError::Mismatch));
                    let mut dropped = terms.clone();
                    dropped.remove(index);
                    assert!(check(&dropped).is_err());
                    if index + 1 < terms.len() {
                        let mut reordered = terms.clone();
                        reordered.swap(index, index + 1);
                        assert!(check(&reordered).is_err());
                    }
                }
                let mut extra = terms;
                extra.push([0; 32].to_vec());
                assert_eq!(check(&extra), Err(VerifyError::Malformed));
            }
        }
    }

    #[test]
    fn proof_must_bind_both_expected_roots() {
        let leaves: Vec<_> = (0..9u8).map(|index| merkle_leaf(&[index])).collect();
        let source_root = root(&leaves[..5]);
        let target_root = root(&leaves);
        let terms = proof(5, &leaves);
        let mut wrong_source = source_root;
        wrong_source[0] ^= 1;
        let mut wrong_target = target_root;
        wrong_target[0] ^= 1;
        for (old, new) in [
            (&wrong_source, &target_root),
            (&source_root, &wrong_target),
            (&wrong_source, &wrong_target),
        ] {
            assert_eq!(
                verify_consistency(5, 9, old, new, &terms),
                Err(VerifyError::Mismatch)
            );
        }
    }

    #[test]
    fn zero_reversed_and_incorrect_sizes_are_rejected() {
        for (source, target) in [(0, 0), (0, 1), (1, 0), (5, 4), (u64::MAX, 1)] {
            assert_eq!(
                verify_consistency(source, target, &[0; 32], &[0; 32], &[]),
                Err(VerifyError::Malformed),
            );
        }
        let leaves: Vec<_> = (0..9u8).map(|index| merkle_leaf(&[index])).collect();
        let source_root = root(&leaves[..5]);
        let target_root = root(&leaves);
        let terms = proof(5, &leaves);
        for (source, target) in [(4, 9), (6, 9), (5, 8), (5, u64::MAX)] {
            assert!(
                verify_consistency(source, target, &source_root, &target_root, &terms).is_err(),
                "incompatible tree sizes {source}, {target}",
            );
        }
        assert_eq!(
            verify_consistency(1, 2, &[0; 32], &[0; 32], &[]),
            Err(VerifyError::Malformed)
        );
    }

    #[test]
    fn equal_sizes_accept_empty_or_matching_singleton_proof() {
        let root = merkle_leaf(b"root");
        let different = merkle_leaf(b"different");
        for size in [1, 3, 64, 129, u64::MAX] {
            for terms in [Vec::new(), alloc::vec![root.to_vec()]] {
                assert_eq!(verify_consistency(size, size, &root, &root, &terms), Ok(()));
                assert_eq!(
                    verify_consistency(size, size, &root, &different, &terms),
                    Err(VerifyError::Mismatch)
                );
            }
            assert_eq!(
                verify_consistency(size, size, &root, &root, &[different.to_vec()]),
                Err(VerifyError::Mismatch)
            );
            assert_eq!(
                verify_consistency(size, size, &root, &root, &[root.to_vec(), root.to_vec()]),
                Err(VerifyError::Mismatch)
            );
            assert_eq!(
                verify_consistency(size, size, &root, &root, &[alloc::vec![0; 31]]),
                Err(VerifyError::Malformed)
            );
        }
    }

    // The rightmost leaf's path has only left siblings. Construct it by
    // recursively splitting the tree, independently of the verifier's
    // fold and of the growth-proof cursor algorithm.
    fn right_edge_proof(leaves: &[[u8; 32]]) -> Vec<Vec<u8>> {
        if leaves.len() == 1 {
            return alloc::vec![leaves[0].to_vec()];
        }
        let boundary = split(leaves.len() as u64) as usize;
        let mut terms = right_edge_proof(&leaves[boundary..]);
        terms.push(root(&leaves[..boundary]).to_vec());
        terms
    }

    #[test]
    fn equal_sizes_accept_right_edge_paths_and_authenticate_every_term() {
        let leaves: Vec<_> = (0..129u64)
            .map(|index| merkle_leaf(&index.to_be_bytes()))
            .collect();
        for size in 2..=leaves.len() {
            let expected = root(&leaves[..size]);
            let terms = right_edge_proof(&leaves[..size]);
            let check = |candidate: &[Vec<u8>]| {
                verify_consistency(size as u64, size as u64, &expected, &expected, candidate)
            };
            assert_eq!(check(&terms), Ok(()));
            for index in 0..terms.len() {
                let mut changed = terms.clone();
                changed[index][0] ^= 1;
                assert_eq!(check(&changed), Err(VerifyError::Mismatch));
                for length in [0, 31, 33] {
                    let mut malformed = terms.clone();
                    malformed[index] = alloc::vec![0; length];
                    assert_eq!(check(&malformed), Err(VerifyError::Malformed));
                }
                if index + 1 < terms.len() {
                    let mut reordered = terms.clone();
                    reordered.swap(index, index + 1);
                    assert_eq!(check(&reordered), Err(VerifyError::Mismatch));
                }
            }
            assert_eq!(check(&terms[..terms.len() - 1]), Err(VerifyError::Mismatch));
            let mut extra = terms.clone();
            extra.push([0; 32].to_vec());
            assert_eq!(check(&extra), Err(VerifyError::Mismatch));
            let mut wrong_root = expected;
            wrong_root[0] ^= 1;
            assert_eq!(
                verify_consistency(size as u64, size as u64, &expected, &wrong_root, &terms),
                Err(VerifyError::Mismatch),
            );
            assert_eq!(
                verify_consistency(size as u64, size as u64, &wrong_root, &expected, &terms),
                Err(VerifyError::Mismatch),
            );
        }
    }

    #[test]
    fn equal_size_path_limit_applies_even_when_all_hashes_match() {
        let mut terms = alloc::vec![merkle_leaf(b"seed").to_vec()];
        let mut expected: [u8; 32] = terms[0].as_slice().try_into().unwrap();
        for index in 0..64u64 {
            let sibling = merkle_leaf(&index.to_be_bytes());
            terms.push(sibling.to_vec());
            expected = merkle_branch(&sibling, &expected);
        }
        assert_eq!(terms.len(), 65);
        assert_eq!(
            verify_consistency(u64::MAX, u64::MAX, &expected, &expected, &terms),
            Ok(()),
        );
        let sibling = merkle_leaf(b"one too many");
        terms.push(sibling.to_vec());
        expected = merkle_branch(&sibling, &expected);
        assert_eq!(
            verify_consistency(u64::MAX, u64::MAX, &expected, &expected, &terms),
            Err(VerifyError::Malformed),
        );
    }

    #[test]
    fn live_equal_size_proof_authenticates_seed_and_left_sibling() {
        use crate::immudb::schema::{ImmutableState, VerifiableTx};
        use crate::immudb::verify::recompute_alh;
        use crate::immudb::wire::{decode_key, decode_len_delim, skip_field, WireType};

        // VerifiableEntry wraps the VerifiableTx in field 2. This
        // captured read is anchored at tx3 itself, whose tree has size2.
        let bytes = include_bytes!("../../tests/proof_vectors/inclusion_v1_w0003.bin");
        let mut cursor = 0;
        let mut transaction = None;
        while cursor < bytes.len() {
            let (tag, kind) = decode_key(bytes, &mut cursor).unwrap();
            if tag == 2 && kind == WireType::Len {
                let body = decode_len_delim(bytes, &mut cursor, bytes.len()).unwrap();
                transaction = Some(VerifiableTx::decode(body).unwrap());
            } else {
                skip_field(bytes, &mut cursor, kind).unwrap();
            }
        }
        let proof = transaction.unwrap().dual_proof.unwrap();
        let source = proof.source_tx_header.unwrap();
        let target = proof.target_tx_header.unwrap();
        assert_eq!((source.id, target.id), (3, 3));
        assert_eq!((source.bl_tx_id, target.bl_tx_id), (2, 2));
        assert_eq!(proof.consistency_proof.len(), 2);
        let state = ImmutableState::decode(include_bytes!(
            "../../tests/proof_vectors/state_v1_w0003.bin"
        ))
        .unwrap();
        assert_eq!(recompute_alh(&source).unwrap().as_slice(), state.tx_hash);
        assert_eq!(recompute_alh(&target).unwrap().as_slice(), state.tx_hash);
        let old_root: [u8; 32] = source.bl_root.as_slice().try_into().unwrap();
        let new_root: [u8; 32] = target.bl_root.as_slice().try_into().unwrap();
        assert_eq!(
            verify_consistency(2, 2, &old_root, &new_root, &proof.consistency_proof),
            Ok(()),
        );
        for index in 0..proof.consistency_proof.len() {
            let mut tampered = proof.consistency_proof.clone();
            tampered[index][0] ^= 1;
            assert_eq!(
                verify_consistency(2, 2, &old_root, &new_root, &tampered),
                Err(VerifyError::Mismatch),
            );
        }
    }

    #[test]
    fn malformed_hash_lengths_fail_at_every_position() {
        let leaves: Vec<_> = (0..9u8).map(|index| merkle_leaf(&[index])).collect();
        let source_root = root(&leaves[..5]);
        let target_root = root(&leaves);
        let terms = proof(5, &leaves);
        for index in 0..terms.len() {
            for length in [0, 1, 31, 33, 64] {
                let mut malformed = terms.clone();
                malformed[index] = alloc::vec![0; length];
                assert_eq!(
                    verify_consistency(5, 9, &source_root, &target_root, &malformed),
                    Err(VerifyError::Malformed)
                );
            }
        }
    }

    // A tree of identical leaves lets the reference constructor cover
    // u64-sized trees without materializing them: each perfect subtree
    // root is computed by repeatedly hashing two equal child roots.
    fn uniform_root(size: u64) -> [u8; 32] {
        assert!(size > 0);
        if size.is_power_of_two() {
            let mut hash = merkle_leaf(b"uniform leaf");
            for _ in 0..size.trailing_zeros() {
                hash = merkle_branch(&hash, &hash);
            }
            hash
        } else {
            let boundary = split(size);
            merkle_branch(&uniform_root(boundary), &uniform_root(size - boundary))
        }
    }

    fn uniform_proof(source: u64, target: u64) -> Vec<Vec<u8>> {
        if source == target {
            return alloc::vec![uniform_root(source).to_vec()];
        }
        let boundary = split(target);
        if source <= boundary {
            let mut terms = uniform_proof(source, boundary);
            terms.push(uniform_root(target - boundary).to_vec());
            terms
        } else {
            let mut terms = uniform_proof(source - boundary, target - boundary);
            terms.push(uniform_root(boundary).to_vec());
            terms
        }
    }

    #[test]
    fn extreme_sizes_do_not_overflow_and_use_bounded_proofs() {
        for (source, target) in [
            (1, u64::MAX),
            (1, 1 << 63),
            (2, (1 << 63) + 1),
            ((1 << 63) - 1, (1 << 63) + 1),
            (1 << 63, u64::MAX),
            (u64::MAX - 2, u64::MAX),
            (u64::MAX - 1, u64::MAX),
        ] {
            let source_root = uniform_root(source);
            let target_root = uniform_root(target);
            let terms = uniform_proof(source, target);
            assert!(terms.len() <= 65);
            assert_eq!(
                verify_consistency(source, target, &source_root, &target_root, &terms),
                Ok(())
            );
            assert_eq!(
                verify_consistency(
                    source,
                    target,
                    &source_root,
                    &target_root,
                    &terms[..terms.len() - 1]
                ),
                Err(VerifyError::Malformed)
            );
            let mut extra = terms;
            extra.push([0; 32].to_vec());
            assert_eq!(
                verify_consistency(source, target, &source_root, &target_root, &extra),
                Err(VerifyError::Malformed)
            );
        }
    }
}
