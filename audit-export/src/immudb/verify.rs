// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Immudb proof verifier — clean-room Merkle + linear-chain +
//! ECDSA-P256 signed-state checker.
//!
//! ## Scope
//!
//! This module implements the cryptographic verification steps a
//! correct immudb client performs on every `verifiableSet`
//! response, before persisting the new state via
//! [`crate::immudb::state::StateStore::save`]:
//!
//! 1. **Transaction verification** — recomputes entry digests,
//!    the entry Merkle root (`Eh`), and the transaction accumulator
//!    linear hash (`Alh`) for header versions 0 and 1. Metadata is
//!    accepted only when empty; unsupported hash encodings fail closed.
//! 2. **Inclusion proof** — RFC 6962-style walk from a leaf
//!    hash up sibling terms to a tree root, with `0x00` /
//!    `0x01` domain-separation prefixes.
//! 3. **Linear proof** — chained SHA-256 from `sourceAlh`
//!    through the proof terms to a final hash that must equal
//!    `targetAlh`.
//! 4. **ECDSA-P256 signed-state verification** — the server signs
//!    `(db_len_be32 || db || txId_be64 || txHash)` and the client
//!    checks against a separately fingerprint-pinned signing key.
//!
//! The dual-proof primitives live in [`super::consistency`] and are
//! re-exported here. Callers must supply independently authenticated
//! transaction IDs and hashes, not expectations copied from a proof.
//!
//! ## Threat model
//!
//! Historic CVEs in immudb's first-party SDKs
//! ([GHSA-672p-m5jq-mrh8](https://github.com/codenotary/immudb/security/advisories/GHSA-672p-m5jq-mrh8))
//! were all of the form "verifier accepts a proof it should
//! reject". Every primitive here therefore takes an explicit
//! expected root / target Alh argument and returns
//! `Err(VerifyError::Mismatch)` on any divergence rather than
//! silently succeeding.

use crate::immudb::schema::{InclusionProof, Tx, TxEntry, TxHeader};
use alloc::vec::Vec;
use smallaios_security::sha2::{sha256, Sha256, DIGEST_LEN};

pub use super::consistency::{
    verify_dual_proof, verify_dual_proof_with_linear_bridge, verify_linear,
    verify_linear_advance_proof, verify_linear_proof,
};
pub use super::signed_state::{encode_signed_state_payload, verify_signed_state};

/// Errors surfaced by every verifier function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyError {
    /// A recomputed hash did not match the expected value.
    Mismatch,
    /// A proof structure was malformed (e.g. leaf index > width,
    /// fewer sibling terms than tree depth).
    Malformed,
    /// ECDSA signature or public key was structurally invalid.
    BadSignatureFormat,
    /// ECDSA signature failed verification against the pinned
    /// public key.
    BadSignature,
    /// Server presented a signing public key whose SHA-256
    /// fingerprint does not match the separately pinned signing key.
    PubkeyFingerprintMismatch,
    /// The signed-state payload structure was missing a field
    /// the signature would have covered (no public key, etc.).
    MissingField,
    /// All dual-proof sections validate, but partial binary-tree catch-up
    /// needs a supplemental linear bridge to the authenticated source.
    MissingLinearBridge,
    /// The transaction version has no supported hash encoding.
    UnsupportedVersion,
    /// Metadata needs a hash encoding this verifier does not support.
    UnsupportedMetadata,
}

/// RFC 6962-style leaf hash: `SHA-256(0x00 || data)`.
pub fn merkle_leaf(data: &[u8]) -> [u8; DIGEST_LEN] {
    let mut h = Sha256::new();
    h.update(&[0x00]);
    h.update(data);
    h.finalize()
}

/// RFC 6962-style internal node hash: `SHA-256(0x01 || left || right)`.
pub fn merkle_branch(left: &[u8; DIGEST_LEN], right: &[u8; DIGEST_LEN]) -> [u8; DIGEST_LEN] {
    let mut h = Sha256::new();
    h.update(&[0x01]);
    h.update(left);
    h.update(right);
    h.finalize()
}

/// Hash an entry using the transaction's versioned digest layout.
///
/// Version 0 hashes `key || hValue`; version 1 hashes
/// `metadataLength_be16 || metadata || keyLength_be16 || key || hValue`.
/// Entry metadata is currently supported only when empty. The key and
/// value digest are the store's encoded bytes, including any key prefix.
/// A nonempty value, when supplied, must match its length and digest;
/// verifiable transaction responses may omit values.
pub fn entry_digest(entry: &TxEntry, version: i32) -> Result<[u8; DIGEST_LEN], VerifyError> {
    if !matches!(version, 0 | 1) {
        return Err(VerifyError::UnsupportedVersion);
    }
    let key_len = u16::try_from(entry.key.len()).map_err(|_| VerifyError::Malformed)?;
    if key_len == 0 || entry.h_value.len() != DIGEST_LEN || entry.v_len < 0 {
        return Err(VerifyError::Malformed);
    }
    if entry.metadata.as_ref().is_some_and(|metadata| {
        metadata.deleted || metadata.non_indexable || metadata.unsupported_fields
    }) {
        return Err(VerifyError::UnsupportedMetadata);
    }
    if !entry.value.is_empty() {
        if entry.value.len() != entry.v_len as usize {
            return Err(VerifyError::Malformed);
        }
        if sha256(&entry.value).as_slice() != entry.h_value.as_slice() {
            return Err(VerifyError::Mismatch);
        }
    }

    let mut h = Sha256::new();
    if version == 1 {
        h.update(&0u16.to_be_bytes());
        h.update(&key_len.to_be_bytes());
    }
    h.update(&entry.key);
    h.update(&entry.h_value);
    Ok(h.finalize())
}

/// Recompute a transaction's entry Merkle root in the supplied entry order.
///
/// Leaves are `SHA-256(0x00 || entryDigest)` and paired nodes are
/// `SHA-256(0x01 || left || right)`. An unpaired node is promoted to
/// the next level unchanged; it is never duplicated or padded.
pub fn recompute_eh(tx: &Tx) -> Result<[u8; DIGEST_LEN], VerifyError> {
    let header = tx.header.as_ref().ok_or(VerifyError::MissingField)?;
    if header.nentries <= 0 || header.nentries as usize != tx.entries.len() {
        return Err(VerifyError::Malformed);
    }
    if !matches!(header.version, 0 | 1) {
        return Err(VerifyError::UnsupportedVersion);
    }
    if header.version == 0 && header.nentries > i32::from(u16::MAX) {
        return Err(VerifyError::Malformed);
    }
    let mut nodes = Vec::with_capacity(tx.entries.len());
    for entry in &tx.entries {
        nodes.push(merkle_leaf(&entry_digest(entry, header.version)?));
    }
    let mut width = nodes.len();
    while width > 1 {
        for left in (0..width).step_by(2) {
            nodes[left / 2] = if left + 1 < width {
                merkle_branch(&nodes[left], &nodes[left + 1])
            } else {
                nodes[left]
            };
        }
        width = width.div_ceil(2);
    }
    Ok(nodes[0])
}

/// Recompute a header's accumulator linear hash for versions 0 and 1.
///
/// The inner hash covers `timestamp_be64 || version_be16 || entries ||
/// Eh || blTxId_be64 || blRoot`. Version 0 encodes the entry count as
/// a big-endian u16. Version 1 encodes the metadata length as a
/// big-endian u16, the metadata bytes, then the entry count as a
/// big-endian u32. Only empty metadata is supported.
/// The final ALH is `SHA-256(id_be64 || prevAlh || innerHash)`.
pub fn recompute_alh(header: &TxHeader) -> Result<[u8; DIGEST_LEN], VerifyError> {
    if !matches!(header.version, 0 | 1) {
        return Err(VerifyError::UnsupportedVersion);
    }
    if header.id == 0
        || header.nentries <= 0
        || header.bl_tx_id >= header.id
        || header.prev_alh.len() != DIGEST_LEN
        || header.e_h.len() != DIGEST_LEN
        || header.bl_root.len() != DIGEST_LEN
        || (header.id == 1 && header.prev_alh.as_slice() != sha256(&[]).as_slice())
        || (header.bl_tx_id == 0 && header.bl_root.iter().any(|byte| *byte != 0))
    {
        return Err(VerifyError::Malformed);
    }
    if header
        .metadata
        .as_ref()
        .is_some_and(|metadata| !metadata.is_empty())
    {
        // These are protobuf bytes, not the transaction metadata hash
        // serialization. Hashing them as-is would verify the wrong ALH.
        return Err(VerifyError::UnsupportedMetadata);
    }

    let mut inner = Sha256::new();
    inner.update(&header.ts.to_be_bytes());
    inner.update(&(header.version as u16).to_be_bytes());
    if header.version == 0 {
        let count = u16::try_from(header.nentries).map_err(|_| VerifyError::Malformed)?;
        inner.update(&count.to_be_bytes());
    } else {
        inner.update(&0u16.to_be_bytes());
        inner.update(&(header.nentries as u32).to_be_bytes());
    }
    inner.update(&header.e_h);
    inner.update(&header.bl_tx_id.to_be_bytes());
    inner.update(&header.bl_root);

    let mut alh = Sha256::new();
    alh.update(&header.id.to_be_bytes());
    alh.update(&header.prev_alh);
    alh.update(&inner.finalize());
    Ok(alh.finalize())
}

/// Verify the entries against the header's `Eh`, then return the
/// recomputed transaction ALH. Callers must still bind it to a trusted
/// state or a verified proof; this function alone does not establish trust.
pub fn verify_tx(tx: &Tx) -> Result<[u8; DIGEST_LEN], VerifyError> {
    let header = tx.header.as_ref().ok_or(VerifyError::MissingField)?;
    let alh = recompute_alh(header)?;
    if recompute_eh(tx)?.as_slice() != header.e_h.as_slice() {
        return Err(VerifyError::Mismatch);
    }
    Ok(alh)
}

/// Walk an inclusion proof and assert the recomputed root
/// equals `expected_root`.
///
/// `leaf_hash` is the already-`merkle_leaf`-hashed leaf value.
/// `leaf_index` is the 0-based position of that leaf in the
/// tree of width `tree_width`. `terms` are the sibling hashes
/// from the leaf up to (but not including) the root.
pub fn verify_inclusion(
    leaf_hash: &[u8; DIGEST_LEN],
    leaf_index: u64,
    tree_width: u64,
    terms: &[Vec<u8>],
    expected_root: &[u8; DIGEST_LEN],
) -> Result<(), VerifyError> {
    if tree_width == 0 || leaf_index >= tree_width {
        return Err(VerifyError::Malformed);
    }
    // Single-leaf tree: leaf hash IS the root, no terms expected.
    if tree_width == 1 {
        if !terms.is_empty() {
            return Err(VerifyError::Malformed);
        }
        return if leaf_hash == expected_root {
            Ok(())
        } else {
            Err(VerifyError::Mismatch)
        };
    }
    let mut h = *leaf_hash;
    let mut i = leaf_index;
    let mut w = tree_width;
    let mut term_idx = 0;
    while w > 1 {
        // The last node on an odd-width level has no sibling. Its
        // promotion consumes no term, even across several levels.
        if !i.is_multiple_of(2) || i + 1 < w {
            let term: [u8; DIGEST_LEN] = terms
                .get(term_idx)
                .ok_or(VerifyError::Malformed)?
                .as_slice()
                .try_into()
                .map_err(|_| VerifyError::Malformed)?;
            h = if i.is_multiple_of(2) {
                merkle_branch(&h, &term)
            } else {
                merkle_branch(&term, &h)
            };
            term_idx += 1;
        }
        i /= 2;
        w = w.div_ceil(2);
    }
    if term_idx != terms.len() {
        return Err(VerifyError::Malformed);
    }
    if &h == expected_root {
        Ok(())
    } else {
        Err(VerifyError::Mismatch)
    }
}

/// Wraps [`verify_inclusion`] for a decoded [`InclusionProof`].
/// The proof's `leaf` and `width` are converted to u64 and the
/// terms are passed through as-is.
pub fn verify_inclusion_proof(
    leaf_hash: &[u8; DIGEST_LEN],
    proof: &InclusionProof,
    expected_root: &[u8; DIGEST_LEN],
) -> Result<(), VerifyError> {
    if proof.leaf < 0 || proof.width <= 0 {
        return Err(VerifyError::Malformed);
    }
    verify_inclusion(
        leaf_hash,
        proof.leaf as u64,
        proof.width as u64,
        &proof.terms,
        expected_root,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::immudb::schema::KVMetadata;

    fn d(b: u8) -> [u8; DIGEST_LEN] {
        [b; DIGEST_LEN]
    }

    fn digest_hex(value: &str) -> [u8; DIGEST_LEN] {
        assert_eq!(value.len(), DIGEST_LEN * 2);
        let mut digest = [0; DIGEST_LEN];
        for (index, byte) in digest.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16).unwrap();
        }
        digest
    }

    fn transaction(version: i32) -> Tx {
        let values: [&[u8]; 3] = [b"\x00one", b"\x00two", b"\x00three"];
        let entries = values
            .into_iter()
            .enumerate()
            .map(|(index, value)| TxEntry {
                key: alloc::vec![0, b'a', b'u', b'd', b'i', b't', b'/', b'a' + index as u8],
                h_value: sha256(value).to_vec(),
                v_len: value.len() as i32,
                value: value.to_vec(),
                metadata: None,
            })
            .collect();
        Tx {
            header: Some(TxHeader {
                id: 1,
                prev_alh: sha256(&[]).to_vec(),
                ts: 1_700_000_123,
                version,
                nentries: 3,
                e_h: digest_hex(if version == 0 {
                    "fab865f205982f35c818b935335707cdeaf2a39ba388ec157ece5370ef4c17ab"
                } else {
                    "3f23305d4ab3e89d61db4202bd6377d305bd6149df893c2e569402280255e8c9"
                })
                .to_vec(),
                bl_tx_id: 0,
                bl_root: alloc::vec![0; DIGEST_LEN],
                metadata: None,
            }),
            entries,
        }
    }

    #[test]
    fn transaction_hash_layout_vectors() {
        // Independently calculated from the documented byte layout with
        // Python hashlib. Live immudb fixtures exercise the wire contract
        // separately; these literals detect layout and byte-order changes.
        for (version, entry, root, alh) in [
            (
                0,
                "8b9da45bfe7e09a55fb56ea7682e6815ac4c4047751ffac93e5354fed9d82b82",
                "fab865f205982f35c818b935335707cdeaf2a39ba388ec157ece5370ef4c17ab",
                "a320eea3fe5a5ba48a910a7cf6994b8e4df423184bc903342e94226a5799e949",
            ),
            (
                1,
                "c0fd9239b7fca05e02394c2a8382d6a3f53dc2312bb3d47c63c63ace76c40f60",
                "3f23305d4ab3e89d61db4202bd6377d305bd6149df893c2e569402280255e8c9",
                "48206871fa79da8e24b17e52fe3cce942a6f039f6f4e6c48a87378e0357cd159",
            ),
        ] {
            let tx = transaction(version);
            assert_eq!(entry_digest(&tx.entries[0], version), Ok(digest_hex(entry)));
            assert_eq!(recompute_eh(&tx), Ok(digest_hex(root)));
            assert_eq!(
                recompute_alh(tx.header.as_ref().unwrap()),
                Ok(digest_hex(alh))
            );
            assert_eq!(verify_tx(&tx), Ok(digest_hex(alh)));
        }
    }

    #[test]
    fn transaction_omitted_values_and_empty_metadata_are_supported() {
        for version in [0, 1] {
            let mut tx = transaction(version);
            let expected = verify_tx(&tx).unwrap();
            for entry in &mut tx.entries {
                entry.value.clear();
                entry.metadata = Some(KVMetadata::default());
            }
            tx.header.as_mut().unwrap().metadata = Some(Vec::new());
            assert_eq!(verify_tx(&tx), Ok(expected));
        }
    }

    #[test]
    fn live_genesis_uses_empty_input_digest_as_previous_alh() {
        let response = crate::immudb::schema::VerifiableTx::decode(include_bytes!(
            "../../tests/proof_vectors/tx_w0001.pb"
        ))
        .unwrap();
        let tx = response.tx.unwrap();
        let header = tx.header.as_ref().unwrap();
        assert_eq!(header.id, 1);
        assert_eq!(header.prev_alh.as_slice(), sha256(&[]).as_slice());
        let alh = verify_tx(&tx).unwrap();
        let proof_header = response.dual_proof.unwrap().target_tx_header.unwrap();
        assert_eq!(recompute_alh(&proof_header), Ok(alh));
        let state = crate::immudb::schema::ImmutableState::decode(include_bytes!(
            "../../tests/proof_vectors/state_v1_w0001.bin"
        ))
        .unwrap();
        assert_eq!(state.db, "defaultdb");
        assert_eq!(state.tx_id, header.id);
        assert_eq!(state.tx_hash.as_slice(), alh.as_slice());
        let fingerprint = sha256(&state.signature.as_ref().unwrap().public_key);
        verify_signed_state(&state, &fingerprint).unwrap();

        let mut malformed = header.clone();
        malformed.prev_alh.fill(0);
        assert_eq!(recompute_alh(&malformed), Err(VerifyError::Malformed));
    }

    #[test]
    fn transaction_entry_count_and_order_are_checked() {
        let original = transaction(1);
        for count in [-1, 0, 1, 2, 4] {
            let mut tx = original.clone();
            tx.header.as_mut().unwrap().nentries = count;
            assert_eq!(verify_tx(&tx), Err(VerifyError::Malformed));
        }
        let mut tx = original.clone();
        tx.entries.swap(0, 1);
        assert_eq!(verify_tx(&tx), Err(VerifyError::Mismatch));
        tx = original.clone();
        tx.entries[0].key[1] ^= 1;
        assert_eq!(verify_tx(&tx), Err(VerifyError::Mismatch));
        tx = original;
        tx.entries.clear();
        tx.header.as_mut().unwrap().nentries = 0;
        assert_eq!(recompute_eh(&tx), Err(VerifyError::Malformed));
        assert_eq!(verify_tx(&Tx::default()), Err(VerifyError::MissingField));
        assert_eq!(recompute_eh(&Tx::default()), Err(VerifyError::MissingField));
    }

    #[test]
    fn entry_malformed_lengths_and_mismatched_values_are_rejected() {
        let original = transaction(1).entries.remove(0);
        for len in [0, 31, 33] {
            let mut entry = original.clone();
            entry.h_value = alloc::vec![0; len];
            assert_eq!(entry_digest(&entry, 1), Err(VerifyError::Malformed));
        }
        for len in [0, usize::from(u16::MAX) + 1] {
            let mut entry = original.clone();
            entry.key = alloc::vec![0; len];
            assert_eq!(entry_digest(&entry, 1), Err(VerifyError::Malformed));
        }
        for len in [-1, 0, 3, 5] {
            let mut entry = original.clone();
            entry.v_len = len;
            assert_eq!(entry_digest(&entry, 1), Err(VerifyError::Malformed));
        }
        let mut entry = original;
        entry.value[0] ^= 1;
        assert_eq!(entry_digest(&entry, 1), Err(VerifyError::Mismatch));
    }

    #[test]
    fn transaction_metadata_and_unknown_versions_fail_closed() {
        let original = transaction(1);
        for version in [-1, 2, i32::MAX] {
            let mut tx = original.clone();
            tx.header.as_mut().unwrap().version = version;
            assert_eq!(verify_tx(&tx), Err(VerifyError::UnsupportedVersion));
            assert_eq!(recompute_eh(&tx), Err(VerifyError::UnsupportedVersion));
            assert_eq!(
                entry_digest(&tx.entries[0], version),
                Err(VerifyError::UnsupportedVersion)
            );
        }
        for metadata in [
            KVMetadata {
                deleted: true,
                ..KVMetadata::default()
            },
            KVMetadata {
                non_indexable: true,
                ..KVMetadata::default()
            },
            KVMetadata {
                unsupported_fields: true,
                ..KVMetadata::default()
            },
        ] {
            for version in [0, 1] {
                let mut tx = transaction(version);
                tx.entries[0].metadata = Some(metadata.clone());
                assert_eq!(verify_tx(&tx), Err(VerifyError::UnsupportedMetadata));
            }
        }
        for version in [0, 1] {
            let mut tx = transaction(version);
            tx.header.as_mut().unwrap().metadata = Some(alloc::vec![8, 1]);
            assert_eq!(verify_tx(&tx), Err(VerifyError::UnsupportedMetadata));
        }
    }

    #[test]
    fn header_malformed_dimensions_are_rejected() {
        let original = transaction(1).header.unwrap();
        let mutations: [fn(&mut TxHeader); 14] = [
            |header| header.id = 0,
            |header| header.nentries = 0,
            |header| header.nentries = -1,
            |header| header.bl_tx_id = header.id,
            |header| header.bl_tx_id = header.id + 1,
            |header| header.prev_alh.clear(),
            |header| {
                header.prev_alh.pop();
            },
            |header| header.prev_alh.push(0),
            |header| header.e_h.clear(),
            |header| header.e_h.push(0),
            |header| header.bl_root.clear(),
            |header| header.bl_root.push(0),
            |header| header.prev_alh[0] = 1,
            |header| header.bl_root[0] = 1,
        ];
        for mutate in mutations {
            let mut header = original.clone();
            mutate(&mut header);
            assert_eq!(recompute_alh(&header), Err(VerifyError::Malformed));
        }
        let mut header = original;
        header.version = 0;
        header.nentries = i32::from(u16::MAX) + 1;
        assert_eq!(recompute_alh(&header), Err(VerifyError::Malformed));
        header.version = 1;
        assert!(recompute_alh(&header).is_ok());
    }

    #[test]
    fn header_hash_covers_every_supported_field() {
        let mut original = transaction(1).header.unwrap();
        original.id = 7;
        original.prev_alh = d(1).to_vec();
        original.bl_tx_id = 4;
        original.bl_root = d(2).to_vec();
        let expected = recompute_alh(&original).unwrap();
        let mutations: [fn(&mut TxHeader); 8] = [
            |header| header.id += 1,
            |header| header.prev_alh[0] ^= 1,
            |header| header.ts += 1,
            |header| header.version = 0,
            |header| header.nentries += 1,
            |header| header.e_h[0] ^= 1,
            |header| header.bl_tx_id -= 1,
            |header| header.bl_root[0] ^= 1,
        ];
        for mutate in mutations {
            let mut header = original.clone();
            mutate(&mut header);
            assert_ne!(recompute_alh(&header).unwrap(), expected);
        }
    }

    #[test]
    fn merkle_leaf_distinct_from_branch() {
        // Leaf hash MUST differ from branch hash even with the
        // same underlying bytes — the 0x00/0x01 prefix is what
        // prevents second-preimage attacks.
        let leaf = merkle_leaf(&[1, 2, 3]);
        let branch = merkle_branch(&d(0), &d(0));
        assert_ne!(leaf, branch);
    }

    #[test]
    fn inclusion_single_leaf_tree() {
        let leaf = merkle_leaf(b"only-leaf");
        verify_inclusion(&leaf, 0, 1, &[], &leaf).unwrap();
    }

    #[test]
    fn inclusion_single_leaf_with_extra_term_rejected() {
        let leaf = merkle_leaf(b"only");
        assert_eq!(
            verify_inclusion(&leaf, 0, 1, &alloc::vec![alloc::vec![0u8; 32]], &leaf).unwrap_err(),
            VerifyError::Malformed
        );
    }

    #[test]
    fn inclusion_two_leaf_tree_left() {
        let l0 = merkle_leaf(b"l0");
        let l1 = merkle_leaf(b"l1");
        let root = merkle_branch(&l0, &l1);
        verify_inclusion(&l0, 0, 2, &alloc::vec![l1.to_vec()], &root).unwrap();
    }

    #[test]
    fn inclusion_two_leaf_tree_right() {
        let l0 = merkle_leaf(b"l0");
        let l1 = merkle_leaf(b"l1");
        let root = merkle_branch(&l0, &l1);
        verify_inclusion(&l1, 1, 2, &alloc::vec![l0.to_vec()], &root).unwrap();
    }

    #[test]
    fn inclusion_two_leaf_tree_wrong_root_rejected() {
        let l0 = merkle_leaf(b"l0");
        let l1 = merkle_leaf(b"l1");
        let _root = merkle_branch(&l0, &l1);
        let wrong = d(0xff);
        assert_eq!(
            verify_inclusion(&l0, 0, 2, &alloc::vec![l1.to_vec()], &wrong).unwrap_err(),
            VerifyError::Mismatch
        );
    }

    #[test]
    fn inclusion_four_leaf_balanced_tree() {
        let leaves: Vec<_> = (0..4u8).map(|i| merkle_leaf(&[b'a' + i])).collect();
        let p01 = merkle_branch(&leaves[0], &leaves[1]);
        let p23 = merkle_branch(&leaves[2], &leaves[3]);
        let root = merkle_branch(&p01, &p23);
        // Verify each leaf.
        verify_inclusion(
            &leaves[0],
            0,
            4,
            &alloc::vec![leaves[1].to_vec(), p23.to_vec()],
            &root,
        )
        .unwrap();
        verify_inclusion(
            &leaves[1],
            1,
            4,
            &alloc::vec![leaves[0].to_vec(), p23.to_vec()],
            &root,
        )
        .unwrap();
        verify_inclusion(
            &leaves[2],
            2,
            4,
            &alloc::vec![leaves[3].to_vec(), p01.to_vec()],
            &root,
        )
        .unwrap();
        verify_inclusion(
            &leaves[3],
            3,
            4,
            &alloc::vec![leaves[2].to_vec(), p01.to_vec()],
            &root,
        )
        .unwrap();
    }

    // Reference tree construction splits at the largest power of two
    // below its width, independently of the verifier's level-by-level walk.
    fn reference_tree(leaves: &[[u8; DIGEST_LEN]]) -> [u8; DIGEST_LEN] {
        if leaves.len() == 1 {
            return leaves[0];
        }
        let split = leaves.len().next_power_of_two() / 2;
        merkle_branch(
            &reference_tree(&leaves[..split]),
            &reference_tree(&leaves[split..]),
        )
    }

    fn reference_inclusion(leaves: &[[u8; DIGEST_LEN]], leaf: usize) -> Vec<Vec<u8>> {
        if leaves.len() == 1 {
            return Vec::new();
        }
        let split = leaves.len().next_power_of_two() / 2;
        if leaf < split {
            let mut terms = reference_inclusion(&leaves[..split], leaf);
            terms.push(reference_tree(&leaves[split..]).to_vec());
            terms
        } else {
            let mut terms = reference_inclusion(&leaves[split..], leaf - split);
            terms.push(reference_tree(&leaves[..split]).to_vec());
            terms
        }
    }

    #[test]
    fn inclusion_all_positions_in_balanced_and_unbalanced_trees() {
        for width in 1..=33 {
            let leaves: Vec<_> = (0..width).map(|leaf| merkle_leaf(&[leaf as u8])).collect();
            let root = reference_tree(&leaves);
            for leaf in 0..width {
                let terms = reference_inclusion(&leaves, leaf);
                assert_eq!(
                    verify_inclusion(&leaves[leaf], leaf as u64, width as u64, &terms, &root),
                    Ok(())
                );
                let mut extra = terms.clone();
                extra.push(d(0).to_vec());
                assert_eq!(
                    verify_inclusion(&leaves[leaf], leaf as u64, width as u64, &extra, &root),
                    Err(VerifyError::Malformed)
                );
                if !terms.is_empty() {
                    assert_eq!(
                        verify_inclusion(
                            &leaves[leaf],
                            leaf as u64,
                            width as u64,
                            &terms[..terms.len() - 1],
                            &root
                        ),
                        Err(VerifyError::Malformed)
                    );
                    let mut corrupt = terms;
                    corrupt[0][0] ^= 1;
                    assert_eq!(
                        verify_inclusion(&leaves[leaf], leaf as u64, width as u64, &corrupt, &root),
                        Err(VerifyError::Mismatch)
                    );
                }
            }
        }
    }

    #[test]
    fn entry_roots_match_independently_split_trees() {
        for width in 1..=33 {
            let mut tx = transaction(1);
            let template = tx.entries[0].clone();
            tx.entries = (0..width)
                .map(|index| {
                    let mut entry = template.clone();
                    entry.key.push(index as u8);
                    entry
                })
                .collect();
            tx.header.as_mut().unwrap().nentries = width;
            let leaves: Vec<_> = tx
                .entries
                .iter()
                .map(|entry| merkle_leaf(&entry_digest(entry, 1).unwrap()))
                .collect();
            assert_eq!(recompute_eh(&tx), Ok(reference_tree(&leaves)));
        }
    }

    #[test]
    fn inclusion_invalid_widths_and_positions_are_rejected() {
        assert_eq!(
            verify_inclusion(&d(0), 0, 0, &[], &d(0)),
            Err(VerifyError::Malformed)
        );
        assert_eq!(
            verify_inclusion(&d(0), u64::MAX, u64::MAX, &[], &d(0)),
            Err(VerifyError::Malformed)
        );
        // Largest allowed position must not overflow sibling arithmetic.
        assert_eq!(
            verify_inclusion(&d(0), u64::MAX - 1, u64::MAX, &[], &d(0)),
            Err(VerifyError::Malformed)
        );
        for (leaf, width) in [(-1, 3), (0, 0), (0, -1), (3, 3)] {
            let proof = InclusionProof {
                leaf,
                width,
                terms: Vec::new(),
            };
            assert_eq!(
                verify_inclusion_proof(&d(0), &proof, &d(0)),
                Err(VerifyError::Malformed)
            );
        }
    }

    #[test]
    fn inclusion_leaf_out_of_range_rejected() {
        let leaf = merkle_leaf(b"x");
        assert_eq!(
            verify_inclusion(&leaf, 5, 4, &[], &leaf).unwrap_err(),
            VerifyError::Malformed
        );
    }

    #[test]
    fn inclusion_bad_term_length_rejected() {
        let l0 = merkle_leaf(b"l0");
        let l1 = merkle_leaf(b"l1");
        let root = merkle_branch(&l0, &l1);
        assert_eq!(
            verify_inclusion(&l0, 0, 2, &alloc::vec![alloc::vec![0u8; 16]], &root).unwrap_err(),
            VerifyError::Malformed
        );
    }
}
