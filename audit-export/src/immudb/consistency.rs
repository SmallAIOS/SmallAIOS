// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Consistency between authenticated immudb transaction states.
//!
//! The caller supplies the expected transaction IDs AND accumulator hashes.
//! Header recomputation binds the binary-tree sizes/roots to those hashes;
//! none of those expectations may be taken only from the untrusted proof.
//! Hash layouts follow the pinned v1.11.0 wire protocol. Implemented using
//! independent Rust primitives, without upstream implementation code.

use super::consistency_tree::verify_consistency;
use super::schema::{DualProof, LinearAdvanceProof, LinearProof};
use super::verify::{merkle_leaf, recompute_alh, verify_inclusion, VerifyError};
use alloc::vec::Vec;
use smallaios_security::sha2::{Sha256, DIGEST_LEN};

type Digest = [u8; DIGEST_LEN];

fn digest(bytes: &[u8]) -> Result<Digest, VerifyError> {
    bytes.try_into().map_err(|_| VerifyError::Malformed)
}

fn advance(previous: &Digest, id: u64, inner_hash: &Digest) -> Digest {
    let mut hash = Sha256::new();
    hash.update(&id.to_be_bytes());
    hash.update(previous);
    hash.update(inner_hash);
    hash.finalize()
}

/// Verify a linear proof, including its first (source ALH) term.
/// Subsequent terms are transaction inner hashes; each step hashes the
/// next transaction ID, previous ALH, and inner hash in that order.
pub fn verify_linear(
    source_tx_id: u64,
    target_tx_id: u64,
    source_alh: &Digest,
    terms: &[Vec<u8>],
    target_alh: &Digest,
) -> Result<(), VerifyError> {
    if source_tx_id == 0 || source_tx_id > target_tx_id {
        return Err(VerifyError::Malformed);
    }
    // source > 0 guarantees this addition cannot overflow even at u64::MAX.
    let expected_terms = target_tx_id - source_tx_id + 1;
    if u64::try_from(terms.len()).ok() != Some(expected_terms) {
        return Err(VerifyError::Malformed);
    }
    let mut current = digest(&terms[0])?;
    if &current != source_alh {
        return Err(VerifyError::Mismatch);
    }
    for (offset, term) in terms.iter().enumerate().skip(1) {
        let id = source_tx_id + offset as u64;
        current = advance(&current, id, &digest(term)?);
    }
    if &current != target_alh {
        return Err(VerifyError::Mismatch);
    }
    Ok(())
}

/// Verify the proof's IDs against independently supplied expected IDs.
pub fn verify_linear_proof(
    proof: &LinearProof,
    source_tx_id: u64,
    target_tx_id: u64,
    source_alh: &Digest,
    target_alh: &Digest,
) -> Result<(), VerifyError> {
    if proof.source_tx_id != source_tx_id || proof.target_tx_id != target_tx_id {
        return Err(VerifyError::Mismatch);
    }
    verify_linear(
        source_tx_id,
        target_tx_id,
        source_alh,
        &proof.terms,
        target_alh,
    )
}

/// Bind the previously unhashed linear tail to the target binary tree.
///
/// The first term is ALH(start + 1). Every interior ALH must have an
/// inclusion proof in the target tree; subsequent terms advance the
/// chain to `end_alh`, whose inclusion is established by the caller.
/// This check is mandatory when the consumed tail has interior nodes.
pub fn verify_linear_advance_proof(
    proof: Option<&LinearAdvanceProof>,
    start_tx_id: u64,
    end_tx_id: u64,
    end_alh: &Digest,
    tree_root: &Digest,
    tree_size: u64,
) -> Result<(), VerifyError> {
    if end_tx_id < start_tx_id || end_tx_id > tree_size {
        return Err(VerifyError::Malformed);
    }
    let distance = end_tx_id - start_tx_id;
    if distance <= 1 {
        // No interior nodes need proofs. Do not silently accept unused data.
        if proof.is_some_and(|p| !p.linear_proof_terms.is_empty() || !p.inclusion_proofs.is_empty())
        {
            return Err(VerifyError::Malformed);
        }
        return Ok(());
    }
    let proof = proof.ok_or(VerifyError::MissingField)?;
    if u64::try_from(proof.linear_proof_terms.len()).ok() != Some(distance)
        || u64::try_from(proof.inclusion_proofs.len()).ok() != Some(distance - 1)
    {
        return Err(VerifyError::Malformed);
    }
    let mut current = digest(&proof.linear_proof_terms[0])?;
    for (offset, inclusion) in proof.inclusion_proofs.iter().enumerate() {
        let id = start_tx_id + offset as u64 + 1;
        // The pinned server sends only terms (leaf/width default to zero).
        // If explicit indices are present, require agreement; never use
        // server-selected indices in place of the authenticated context.
        if (inclusion.leaf != 0 || inclusion.width != 0)
            && (u64::try_from(inclusion.leaf).ok() != Some(id - 1)
                || u64::try_from(inclusion.width).ok() != Some(tree_size))
        {
            return Err(VerifyError::Malformed);
        }
        verify_inclusion(
            &merkle_leaf(&current),
            id - 1,
            tree_size,
            &inclusion.terms,
            tree_root,
        )?;
        current = advance(
            &current,
            id + 1,
            &digest(&proof.linear_proof_terms[offset + 1])?,
        );
    }
    if &current != end_alh {
        return Err(VerifyError::Mismatch);
    }
    Ok(())
}

/// Verify a v1 dual proof between independently authenticated states.
///
/// Checks both header ALHs, source inclusion, binary-tree consistency,
/// last-leaf inclusion, the remaining linear chain, and the consumed
/// linear tail. Missing or malformed required proof sections fail closed.
/// A partially indexed tail can require supplemental proof data; use
/// [`verify_dual_proof_with_linear_bridge`] for that case. This entrypoint
/// returns `MissingLinearBridge` rather than accepting an unbound history.
pub fn verify_dual_proof(
    proof: &DualProof,
    source_tx_id: u64,
    target_tx_id: u64,
    source_alh: &Digest,
    target_alh: &Digest,
) -> Result<(), VerifyError> {
    verify_dual_proof_with_linear_bridge(
        proof,
        source_tx_id,
        target_tx_id,
        source_alh,
        target_alh,
        None,
    )
}

/// Verify all dual-proof sections, with a supplemental linear bridge when
/// binary indexing has advanced only partway through the trusted old tail.
///
/// If `source.blTxId < target.blTxId < source.id - 1`, the wire dual proof
/// does not connect its newly indexed last ALH back to the trusted source.
/// Require a separate linear proof from `target.blTxId` to `source.id`.
/// Its endpoints are checked here, not trusted from the supplied bridge.
/// A bridge is unnecessary (and rejected) for every other profile. When
/// indexing ends at the source's immediate predecessor, its authenticated
/// `prevAlh` supplies the binding directly.
pub fn verify_dual_proof_with_linear_bridge(
    proof: &DualProof,
    source_tx_id: u64,
    target_tx_id: u64,
    source_alh: &Digest,
    target_alh: &Digest,
    linear_bridge: Option<&LinearProof>,
) -> Result<(), VerifyError> {
    if source_tx_id == 0 || source_tx_id > target_tx_id {
        return Err(VerifyError::Malformed);
    }
    let source = proof
        .source_tx_header
        .as_ref()
        .ok_or(VerifyError::MissingField)?;
    let target = proof
        .target_tx_header
        .as_ref()
        .ok_or(VerifyError::MissingField)?;
    if source.id != source_tx_id || target.id != target_tx_id {
        return Err(VerifyError::Mismatch);
    }
    if &recompute_alh(source)? != source_alh || &recompute_alh(target)? != target_alh {
        return Err(VerifyError::Mismatch);
    }
    if source.bl_tx_id > target.bl_tx_id {
        return Err(VerifyError::Malformed);
    }
    let old_root = digest(&source.bl_root)?;
    let new_root = digest(&target.bl_root)?;
    let through_tree = source_tx_id < target.bl_tx_id;
    if through_tree {
        verify_inclusion(
            &merkle_leaf(source_alh),
            source_tx_id - 1,
            target.bl_tx_id,
            &proof.inclusion_proof,
            &new_root,
        )?;
    } else if !proof.inclusion_proof.is_empty() {
        return Err(VerifyError::Malformed);
    }
    if source.bl_tx_id != 0 {
        verify_consistency(
            source.bl_tx_id,
            target.bl_tx_id,
            &old_root,
            &new_root,
            &proof.consistency_proof,
        )?;
    } else if !proof.consistency_proof.is_empty() {
        return Err(VerifyError::Malformed);
    }
    let tree_end_alh = if target.bl_tx_id != 0 {
        let last = digest(&proof.target_bl_tx_alh)?;
        verify_inclusion(
            &merkle_leaf(&last),
            target.bl_tx_id - 1,
            target.bl_tx_id,
            &proof.last_inclusion_proof,
            &new_root,
        )?;
        last
    } else {
        if !proof.last_inclusion_proof.is_empty()
            || (!proof.target_bl_tx_alh.is_empty() && proof.target_bl_tx_alh != [0; DIGEST_LEN])
        {
            return Err(VerifyError::Malformed);
        }
        [0; DIGEST_LEN]
    };
    let linear = proof
        .linear_proof
        .as_ref()
        .ok_or(VerifyError::MissingField)?;
    if source_tx_id == target.bl_tx_id && &tree_end_alh != source_alh {
        return Err(VerifyError::Mismatch);
    }
    let indexed_old_tail = target.bl_tx_id > source.bl_tx_id && target.bl_tx_id < source_tx_id;
    let needs_bridge = indexed_old_tail && target.bl_tx_id < source_tx_id - 1;
    if !needs_bridge {
        if linear_bridge.is_some() {
            return Err(VerifyError::Malformed);
        }
        if indexed_old_tail && tree_end_alh != digest(&source.prev_alh)? {
            return Err(VerifyError::Mismatch);
        }
    }
    let (linear_start_id, linear_start_alh, advance_end_id, advance_end_alh) = if through_tree {
        (target.bl_tx_id, &tree_end_alh, source_tx_id, source_alh)
    } else {
        (source_tx_id, source_alh, target.bl_tx_id, &tree_end_alh)
    };
    verify_linear_proof(
        linear,
        linear_start_id,
        target_tx_id,
        linear_start_alh,
        target_alh,
    )?;
    verify_linear_advance_proof(
        proof.linear_advance_proof.as_ref(),
        source.bl_tx_id,
        advance_end_id,
        advance_end_alh,
        &new_root,
        target.bl_tx_id,
    )?;
    // Only report the retrievable missing bridge after every other
    // section validates. A client may use this distinct error to fetch
    // one historical read, never to speculate on malformed peer input.
    if needs_bridge {
        verify_linear_proof(
            linear_bridge.ok_or(VerifyError::MissingLinearBridge)?,
            target.bl_tx_id,
            source_tx_id,
            &tree_end_alh,
            source_alh,
        )?;
    }
    Ok(())
}
