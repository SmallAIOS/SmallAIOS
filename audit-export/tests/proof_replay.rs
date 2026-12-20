// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Offline replay of unmodified responses from the pinned live immudb server.
//! Full dual proofs are checked against independently signature-authenticated
//! source/target anchors, including the captured long linear-advance cases.

use smallaios_audit_export::immudb::{
    schema::{DualProof, ImmutableState, InclusionProof, TxHeader, VerifiableTx},
    verify::{
        entry_digest, merkle_leaf, recompute_alh, verify_dual_proof, verify_inclusion_proof,
        verify_linear_proof, verify_signed_state, verify_tx, VerifyError,
    },
    wire::{decode_key, decode_len_delim, skip_field, WireType},
};
use smallaios_security::sha2::sha256;
use std::{collections::BTreeMap, path::PathBuf, sync::OnceLock};

const WIDTHS: [usize; 28] = [
    1, 2, 3, 4, 5, 7, 8, 9, 15, 16, 17, 31, 32, 33, 63, 64, 65, 127, 128, 129, 255, 256, 257, 511,
    512, 513, 1023, 1024,
];

fn load(name: &str) -> Vec<u8> {
    load_from("proof_vectors", name)
}

fn load_from(directory: &str, name: &str) -> Vec<u8> {
    std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join(directory)
            .join(name),
    )
    .unwrap()
}

fn field(input: &[u8], wanted: u32) -> &[u8] {
    let mut cursor = 0;
    while cursor < input.len() {
        let (tag, kind) = decode_key(input, &mut cursor).unwrap();
        if tag == wanted && kind == WireType::Len {
            return decode_len_delim(input, &mut cursor, 32 * 1024 * 1024).unwrap();
        }
        skip_field(input, &mut cursor, kind).unwrap();
    }
    panic!("missing field {wanted}");
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn signing_pin() -> [u8; 32] {
    pin_from_provenance(include_str!("proof_vectors/PROVENANCE.txt"))
}

fn pin_from_provenance(provenance: &str) -> [u8; 32] {
    let pin = provenance
        .lines()
        .find_map(|line| line.strip_prefix("state-signing key SHA-256 (uncompressed SEC1): "))
        .unwrap();
    let mut bytes = [0; 32];
    for (index, slot) in bytes.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&pin[index * 2..index * 2 + 2], 16).unwrap();
    }
    bytes
}

#[test]
fn fixture_checksums_match_capture_manifest() {
    let mut count = 0;
    for line in include_str!("proof_vectors/SHA256SUMS").lines() {
        let (digest, name) = line.split_once("  ").unwrap();
        assert_eq!(
            hex(&sha256(&load(name))),
            digest,
            "fixture modified: {name}"
        );
        count += 1;
    }
    assert_eq!(count, 106);
}

#[test]
fn live_transaction_hashes_match_authenticated_server_states() {
    let pin = signing_pin();
    for (index, width) in WIDTHS.into_iter().enumerate() {
        let verified = VerifiableTx::decode(&load(&format!("tx_w{width:04}.pb"))).unwrap();
        let tx = verified.tx.as_ref().unwrap();
        assert_eq!(tx.entries.len(), width);
        let alh = verify_tx(tx).unwrap_or_else(|error| panic!("width {width}: {error:?}"));
        let state = ImmutableState::decode(&load(&format!("state_v1_w{width:04}.bin"))).unwrap();
        verify_signed_state(&state, &pin).unwrap();
        assert_eq!(state.tx_id, index as u64 + 1);
        assert_eq!(state.tx_hash, alh);
        // The capture requested proveSinceTx = previous transaction ID.
        // The initial request used zero, for which the server returns an
        // identity proof at transaction 1. Expected IDs come from that
        // capture sequence, never from the proof's untrusted headers.
        let source_id = (index as u64).max(1);
        let source = ImmutableState::decode(&load(&format!(
            "state_v1_w{:04}.bin",
            WIDTHS[source_id as usize - 1],
        )))
        .unwrap();
        verify_signed_state(&source, &pin).unwrap();
        assert_eq!(source.tx_id, source_id);
        verify_dual_proof(
            verified.dual_proof.as_ref().unwrap(),
            source_id,
            state.tx_id,
            &source.tx_hash.as_slice().try_into().unwrap(),
            &alh,
        )
        .unwrap_or_else(|error| panic!("captured set {source_id}->{}: {error:?}", state.tx_id));
        let mut tampered = tx.clone();
        tampered.entries[0].h_value[0] ^= 1;
        assert_eq!(verify_tx(&tampered), Err(VerifyError::Mismatch));
    }
}

#[test]
fn live_inclusion_proofs_cover_singleton_odd_and_power_of_two_widths() {
    let pin = signing_pin();
    for width in WIDTHS {
        let bytes = load(&format!("inclusion_v1_w{width:04}.bin"));
        let transaction = VerifiableTx::decode(field(&bytes, 2)).unwrap();
        let proof = InclusionProof::decode(field(&bytes, 3)).unwrap();
        assert_eq!(proof.width as usize, width);
        let tx = transaction.tx.as_ref().unwrap();
        let alh = verify_tx(tx).unwrap();
        let header = tx.header.as_ref().unwrap();
        let state = ImmutableState::decode(&load(&format!("state_v1_w{width:04}.bin"))).unwrap();
        verify_signed_state(&state, &pin).unwrap();
        assert_eq!(state.tx_id, header.id);
        assert_eq!(state.tx_hash, alh);
        verify_signed_state(
            &ImmutableState {
                db: state.db,
                tx_id: header.id,
                tx_hash: alh.to_vec(),
                signature: transaction.signature.clone(),
            },
            &pin,
        )
        .unwrap();
        // VerifiableGet was captured with proveSinceTx = 0, yielding an
        // identity dual proof for this independently signed transaction.
        verify_dual_proof(
            transaction.dual_proof.as_ref().unwrap(),
            header.id,
            header.id,
            &alh,
            &alh,
        )
        .unwrap_or_else(|error| panic!("captured get identity {}: {error:?}", header.id));
        let leaf =
            merkle_leaf(&entry_digest(&tx.entries[proof.leaf as usize], header.version).unwrap());
        let root: [u8; 32] = header.e_h.as_slice().try_into().unwrap();
        verify_inclusion_proof(&leaf, &proof, &root)
            .unwrap_or_else(|error| panic!("width {width}: {error:?}"));
        let mut wrong_leaf = leaf;
        wrong_leaf[0] ^= 1;
        assert_eq!(
            verify_inclusion_proof(&wrong_leaf, &proof, &root),
            Err(VerifyError::Mismatch)
        );
        let mut invalid_index = proof.clone();
        invalid_index.leaf = invalid_index.width;
        assert_eq!(
            verify_inclusion_proof(&leaf, &invalid_index, &root),
            Err(VerifyError::Malformed)
        );
    }
}

#[test]
fn live_dual_proofs_verify_against_captured_signed_states() {
    let pin = signing_pin();
    let target = ImmutableState::decode(&load("state_v1_w1024.bin")).unwrap();
    verify_signed_state(&target, &pin).unwrap();
    assert_eq!(target.tx_id, 28);
    for source_id in 1..=12 {
        let bytes = load(&format!("dual_v1_{source_id:04}_0028.bin"));
        let transaction = VerifiableTx::decode(field(&bytes, 2)).unwrap();
        let dual = transaction.dual_proof.as_ref().unwrap();
        let source_header = dual.source_tx_header.as_ref().unwrap();
        let target_header = dual.target_tx_header.as_ref().unwrap();
        assert_eq!(source_header.id, source_id as u64);
        assert_eq!(target_header.id, 28);
        let source = ImmutableState::decode(&load(&format!(
            "state_v1_w{:04}.bin",
            WIDTHS[source_id - 1]
        )))
        .unwrap();
        verify_signed_state(&source, &pin).unwrap();
        assert_eq!(source.tx_id, source_id as u64);
        assert_eq!(
            recompute_alh(source_header).unwrap().as_slice(),
            source.tx_hash
        );
        assert_eq!(
            recompute_alh(target_header).unwrap().as_slice(),
            target.tx_hash
        );
        assert!(!dual.inclusion_proof.is_empty());
        assert!(!dual.last_inclusion_proof.is_empty());
        assert!(dual.linear_proof.is_some());
        verify_dual_proof(
            dual,
            source_id as u64,
            28,
            &source.tx_hash.as_slice().try_into().unwrap(),
            &target.tx_hash.as_slice().try_into().unwrap(),
        )
        .unwrap_or_else(|error| panic!("live dual {source_id}->28: {error:?}"));
    }
}

#[test]
fn derived_tampered_live_states_fail_signature_verification() {
    let pin = signing_pin();
    for width in 1..=5 {
        for change in ["hash", "signature"] {
            let state = ImmutableState::decode(&load(&format!(
                "state_v1_w{width:04}_tampered_{change}.bin"
            )))
            .unwrap();
            assert_eq!(
                verify_signed_state(&state, &pin),
                Err(VerifyError::BadSignature)
            );
        }
    }
}

/// Establish every endpoint independently from a separate, signed
/// VerifiableTxById response. No anchor is obtained from the proof under test.
fn advance_anchors() -> &'static BTreeMap<u64, [u8; 32]> {
    static ANCHORS: OnceLock<BTreeMap<u64, [u8; 32]>> = OnceLock::new();
    ANCHORS.get_or_init(|| {
        let pin = pin_from_provenance(include_str!("advance_vectors/PROVENANCE.txt"));
        let mut anchors = BTreeMap::new();
        for id in 1..=30 {
            let response = VerifiableTx::decode(&load_from(
                "advance_vectors",
                &format!("anchor_tx_{id:04}.pb"),
            ))
            .unwrap();
            let tx = response.tx.as_ref().unwrap();
            assert_eq!(tx.header.as_ref().unwrap().id, id);
            let alh = verify_tx(tx).unwrap();
            verify_signed_state(
                &ImmutableState {
                    db: "defaultdb".into(),
                    tx_id: id,
                    tx_hash: alh.to_vec(),
                    signature: response.signature,
                },
                &pin,
            )
            .unwrap_or_else(|error| panic!("anchor {id}: {error:?}"));
            assert!(anchors.insert(id, alh).is_none());
        }
        let current =
            ImmutableState::decode(&load_from("advance_vectors", "current_state_0030.pb")).unwrap();
        verify_signed_state(&current, &pin).unwrap();
        assert_eq!(current.db, "defaultdb");
        assert_eq!(current.tx_id, 30);
        assert_eq!(current.tx_hash, anchors[&30]);
        anchors
    })
}

fn advance_proof(source: u64, target: u64) -> DualProof {
    VerifiableTx::decode(&load_from(
        "advance_vectors",
        &format!("advance_{source:04}_{target:04}.pb"),
    ))
    .unwrap()
    .dual_proof
    .unwrap()
}

fn verify_anchored(proof: &DualProof, source: u64, target: u64) -> Result<(), VerifyError> {
    let anchors = advance_anchors();
    verify_dual_proof(proof, source, target, &anchors[&source], &anchors[&target])
}

#[test]
fn advance_fixture_checksums_match_capture_manifest() {
    let mut names = std::collections::BTreeSet::new();
    for line in include_str!("advance_vectors/SHA256SUMS").lines() {
        let (digest, name) = line.split_once("  ").unwrap();
        assert_eq!(
            hex(&sha256(&load_from("advance_vectors", name))),
            digest,
            "fixture modified: {name}"
        );
        assert!(names.insert(name));
    }
    assert_eq!(names.len(), 47);
    assert!(names.contains("current_state_0030.pb"));
    for id in 1..=30 {
        assert!(names.contains(format!("anchor_tx_{id:04}.pb").as_str()));
    }
    for case in include_str!("advance_vectors/PROOF_CASES.tsv")
        .lines()
        .skip(1)
    {
        assert!(names.contains(case.split('\t').nth(6).unwrap()));
    }
}

#[test]
fn every_live_advance_response_verifies_against_independent_signed_anchors() {
    let anchors = advance_anchors();
    let pin = pin_from_provenance(include_str!("advance_vectors/PROVENANCE.txt"));
    // The separate 30 self-proven anchor responses are also valid identity
    // proofs; authentication above is independent of this proof check.
    for id in 1..=30 {
        let response = VerifiableTx::decode(&load_from(
            "advance_vectors",
            &format!("anchor_tx_{id:04}.pb"),
        ))
        .unwrap();
        verify_anchored(response.dual_proof.as_ref().unwrap(), id, id)
            .unwrap_or_else(|error| panic!("identity proof {id}: {error:?}"));
    }
    let mut cases = 0;
    let mut nonempty_advance = 0;
    for case in include_str!("advance_vectors/PROOF_CASES.tsv")
        .lines()
        .skip(1)
    {
        let columns: Vec<_> = case.split('\t').collect();
        let source = columns[0].parse().unwrap();
        let target = columns[1].parse().unwrap();
        let response = VerifiableTx::decode(&load_from("advance_vectors", columns[6])).unwrap();
        let tx = response.tx.as_ref().unwrap();
        assert_eq!(tx.header.as_ref().unwrap().id, target);
        assert_eq!(verify_tx(tx).unwrap(), anchors[&target]);
        verify_signed_state(
            &ImmutableState {
                db: "defaultdb".into(),
                tx_id: target,
                tx_hash: anchors[&target].to_vec(),
                signature: response.signature,
            },
            &pin,
        )
        .unwrap();
        let proof = response.dual_proof.unwrap();
        verify_anchored(&proof, source, target)
            .unwrap_or_else(|error| panic!("{}: {error:?}", columns[6]));
        nonempty_advance += usize::from(proof.linear_advance_proof.is_some());
        cases += 1;
    }
    assert_eq!(cases, 16);
    assert_eq!(nonempty_advance, 5);
}

#[test]
fn dual_proof_headers_are_bound_to_the_independent_expected_states() {
    let original = advance_proof(20, 30);
    assert_eq!(verify_anchored(&original, 20, 30), Ok(()));
    let anchors = advance_anchors();
    assert_eq!(
        verify_anchored(&original, 19, 30),
        Err(VerifyError::Mismatch)
    );
    assert_eq!(
        verify_anchored(&original, 20, 29),
        Err(VerifyError::Mismatch)
    );
    let mut wrong_source_hash = anchors[&20];
    wrong_source_hash[0] ^= 1;
    assert_eq!(
        verify_dual_proof(&original, 20, 30, &wrong_source_hash, &anchors[&30]),
        Err(VerifyError::Mismatch)
    );
    let mut wrong_target_hash = anchors[&30];
    wrong_target_hash[31] ^= 1;
    assert_eq!(
        verify_dual_proof(&original, 20, 30, &anchors[&20], &wrong_target_hash),
        Err(VerifyError::Mismatch)
    );
    assert_eq!(
        verify_dual_proof(&original, 0, 30, &anchors[&20], &anchors[&30]),
        Err(VerifyError::Malformed)
    );
    assert_eq!(
        verify_dual_proof(&original, 30, 20, &anchors[&30], &anchors[&20]),
        Err(VerifyError::Malformed)
    );

    for source in [true, false] {
        let mut changed_id = original.clone();
        let mut changed_timestamp = original.clone();
        let mut changed_root = original.clone();
        let mut unsupported_metadata = original.clone();
        let mut unsupported_version = original.clone();
        let mut short_hash = original.clone();
        let header: fn(&mut DualProof) -> &mut TxHeader = if source {
            |proof| proof.source_tx_header.as_mut().unwrap()
        } else {
            |proof| proof.target_tx_header.as_mut().unwrap()
        };
        header(&mut changed_id).id -= 1;
        header(&mut changed_timestamp).ts ^= 1;
        header(&mut changed_root).bl_root[0] ^= 1;
        header(&mut unsupported_metadata).metadata = Some(vec![8, 1]);
        header(&mut unsupported_version).version = 99;
        header(&mut short_hash).prev_alh.pop();
        for proof in [changed_id, changed_timestamp, changed_root] {
            assert_eq!(verify_anchored(&proof, 20, 30), Err(VerifyError::Mismatch));
        }
        assert_eq!(
            verify_anchored(&unsupported_metadata, 20, 30),
            Err(VerifyError::UnsupportedMetadata)
        );
        assert_eq!(
            verify_anchored(&unsupported_version, 20, 30),
            Err(VerifyError::UnsupportedVersion)
        );
        assert_eq!(
            verify_anchored(&short_hash, 20, 30),
            Err(VerifyError::Malformed)
        );
    }
}

#[test]
fn every_dual_proof_section_rejects_tampered_dropped_extra_and_short_terms() {
    type Section = fn(&mut DualProof) -> &mut Vec<Vec<u8>>;
    let sections: [(&str, Section); 5] = [
        ("source inclusion", |proof| &mut proof.inclusion_proof),
        ("tree consistency", |proof| &mut proof.consistency_proof),
        ("last inclusion", |proof| &mut proof.last_inclusion_proof),
        ("linear chain", |proof| {
            &mut proof.linear_proof.as_mut().unwrap().terms
        }),
        ("linear advance", |proof| {
            &mut proof
                .linear_advance_proof
                .as_mut()
                .unwrap()
                .linear_proof_terms
        }),
    ];
    let original = advance_proof(20, 30);
    assert_eq!(verify_anchored(&original, 20, 30), Ok(()));
    for (name, section) in sections {
        let count = section(&mut original.clone()).len();
        assert!(count > 0, "chosen live proof must exercise {name}");
        for index in 0..count {
            let mut tampered = original.clone();
            section(&mut tampered)[index][0] ^= 1;
            assert_eq!(
                verify_anchored(&tampered, 20, 30),
                Err(VerifyError::Mismatch),
                "{name} tampered term {index}"
            );
            let mut dropped = original.clone();
            section(&mut dropped).remove(index);
            assert_eq!(
                verify_anchored(&dropped, 20, 30),
                Err(VerifyError::Malformed),
                "{name} dropped term {index}"
            );
            let mut short = original.clone();
            section(&mut short)[index].pop();
            assert_eq!(
                verify_anchored(&short, 20, 30),
                Err(VerifyError::Malformed),
                "{name} short term {index}"
            );
        }
        let mut extra = original.clone();
        section(&mut extra).push(vec![0; 32]);
        assert_eq!(
            verify_anchored(&extra, 20, 30),
            Err(VerifyError::Malformed),
            "{name} extra term"
        );
    }
    let mut wrong_tree_end = original.clone();
    wrong_tree_end.target_bl_tx_alh[0] ^= 1;
    assert_eq!(
        verify_anchored(&wrong_tree_end, 20, 30),
        Err(VerifyError::Mismatch)
    );
    let mut short_tree_end = original;
    short_tree_end.target_bl_tx_alh.pop();
    assert_eq!(
        verify_anchored(&short_tree_end, 20, 30),
        Err(VerifyError::Malformed)
    );
}

#[test]
fn mandatory_dual_sections_cannot_be_removed() {
    let original = advance_proof(20, 30);
    assert_eq!(verify_anchored(&original, 20, 30), Ok(()));
    let mut missing_source = original.clone();
    missing_source.source_tx_header = None;
    let mut missing_target = original.clone();
    missing_target.target_tx_header = None;
    let mut missing_linear = original.clone();
    missing_linear.linear_proof = None;
    let mut missing_advance = original;
    missing_advance.linear_advance_proof = None;
    for proof in [
        missing_source,
        missing_target,
        missing_linear,
        missing_advance,
    ] {
        assert_eq!(
            verify_anchored(&proof, 20, 30),
            Err(VerifyError::MissingField)
        );
    }
}

#[test]
fn every_advance_inclusion_and_its_context_is_required() {
    let original = advance_proof(20, 30);
    assert_eq!(verify_anchored(&original, 20, 30), Ok(()));
    let nested = &original
        .linear_advance_proof
        .as_ref()
        .unwrap()
        .inclusion_proofs;
    assert_eq!(nested.len(), 9);
    for (index, inclusion) in nested.iter().enumerate() {
        assert_eq!((inclusion.leaf, inclusion.width), (0, 0));
        for term in 0..inclusion.terms.len() {
            let mut tampered = original.clone();
            tampered
                .linear_advance_proof
                .as_mut()
                .unwrap()
                .inclusion_proofs[index]
                .terms[term][0] ^= 1;
            assert_eq!(
                verify_anchored(&tampered, 20, 30),
                Err(VerifyError::Mismatch),
                "advance inclusion {index}, term {term}"
            );
            let mut dropped_term = original.clone();
            dropped_term
                .linear_advance_proof
                .as_mut()
                .unwrap()
                .inclusion_proofs[index]
                .terms
                .remove(term);
            assert_eq!(
                verify_anchored(&dropped_term, 20, 30),
                Err(VerifyError::Malformed)
            );
        }
        let mut dropped_path = original.clone();
        dropped_path
            .linear_advance_proof
            .as_mut()
            .unwrap()
            .inclusion_proofs
            .remove(index);
        assert_eq!(
            verify_anchored(&dropped_path, 20, 30),
            Err(VerifyError::Malformed)
        );
        for (leaf, width) in [(-1, 29), (0, -1), (0, 29), (10 + index as i32, 28)] {
            let mut wrong_context = original.clone();
            let path = &mut wrong_context
                .linear_advance_proof
                .as_mut()
                .unwrap()
                .inclusion_proofs[index];
            path.leaf = leaf;
            path.width = width;
            assert_eq!(
                verify_anchored(&wrong_context, 20, 30),
                Err(VerifyError::Malformed)
            );
        }
    }
    let mut extra_path = original.clone();
    extra_path
        .linear_advance_proof
        .as_mut()
        .unwrap()
        .inclusion_proofs
        .push(nested[0].clone());
    assert_eq!(
        verify_anchored(&extra_path, 20, 30),
        Err(VerifyError::Malformed)
    );
    let mut reversed = original;
    reversed
        .linear_advance_proof
        .as_mut()
        .unwrap()
        .inclusion_proofs
        .swap(0, 1);
    assert_eq!(
        verify_anchored(&reversed, 20, 30),
        Err(VerifyError::Mismatch)
    );
}

#[test]
fn live_linear_chain_checks_ids_term_count_and_each_step() {
    let original = advance_proof(12, 20).linear_proof.unwrap();
    let anchors = advance_anchors();
    let check = |proof: &smallaios_audit_export::immudb::schema::LinearProof| {
        verify_linear_proof(proof, 12, 20, &anchors[&12], &anchors[&20])
    };
    assert_eq!(check(&original), Ok(()));
    assert_eq!(original.terms.len(), 9);
    let mut wrong_source_id = original.clone();
    wrong_source_id.source_tx_id = 11;
    let mut wrong_target_id = original.clone();
    wrong_target_id.target_tx_id = 19;
    for proof in [wrong_source_id, wrong_target_id] {
        assert_eq!(check(&proof), Err(VerifyError::Mismatch));
    }
    for index in 0..original.terms.len() {
        let mut tampered = original.clone();
        tampered.terms[index][0] ^= 1;
        assert_eq!(check(&tampered), Err(VerifyError::Mismatch));
        let mut missing = original.clone();
        missing.terms.remove(index);
        assert_eq!(check(&missing), Err(VerifyError::Malformed));
        let mut short = original.clone();
        short.terms[index].pop();
        assert_eq!(check(&short), Err(VerifyError::Malformed));
    }
    let mut extra = original;
    extra.terms.push(vec![0; 32]);
    assert_eq!(check(&extra), Err(VerifyError::Malformed));
}
