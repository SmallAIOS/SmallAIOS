// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Cross-check the response decoders against pinned live protobuf bytes.
//!
//! The production codecs intentionally encode requests and decode responses.
//! Independent, test-only reverse codecs below reproduce captured response
//! bytes from the decoded values; they do not add unused response encoders
//! to the runtime. CurrentState's unsigned precommitted fields (5 and 6)
//! are explicitly projected out, rather than claiming unknown-field retention.
//!
//! The original live corpus contains no request bytes or KVMetadata. A
//! separately captured `codec_vectors` corpus covers those message types.
//! The separate `advance_vectors` corpus supplies nonempty LinearAdvanceProof
//! messages. Synthetic malformed-wire tests remain explicitly distinguished
//! from those server-produced responses.

use smallaios_audit_export::immudb::{
    schema::{
        DualProof, ImmutableState, InclusionProof, KVMetadata, KeyValue, LinearAdvanceProof,
        LinearProof, SetRequest, Signature, Tx, TxEntry, TxHeader, VerifiableSetRequest,
        VerifiableTx,
    },
    Result,
};
use std::{collections::BTreeMap, fmt::Debug, path::PathBuf};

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

// Independent test encoder: no calls to the production wire encoders.
fn uint(mut value: u64, out: &mut Vec<u8>) {
    while value > 127 {
        out.push((value as u8 & 127) | 128);
        value /= 128;
    }
    out.push(value as u8);
}

fn scalar(tag: u32, value: u64, out: &mut Vec<u8>) {
    if value != 0 {
        uint(u64::from(tag) * 8, out);
        uint(value, out);
    }
}

fn delimited(tag: u32, body: &[u8], out: &mut Vec<u8>) {
    uint(u64::from(tag) * 8 + 2, out);
    uint(body.len() as u64, out);
    out.extend_from_slice(body);
}

fn bytes(tag: u32, value: &[u8], out: &mut Vec<u8>) {
    if !value.is_empty() {
        delimited(tag, value, out);
    }
}

fn repeated_bytes(tag: u32, values: &[Vec<u8>], out: &mut Vec<u8>) {
    for value in values {
        delimited(tag, value, out);
    }
}

fn message<T: Reverse>(tag: u32, value: &Option<T>, out: &mut Vec<u8>) {
    if let Some(value) = value {
        delimited(tag, &value.reverse(), out);
    }
}

trait Reverse {
    fn write_fields(&self, out: &mut Vec<u8>);

    fn reverse(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.write_fields(&mut out);
        out
    }
}

impl Reverse for KVMetadata {
    fn write_fields(&self, out: &mut Vec<u8>) {
        assert!(
            !self.unsupported_fields,
            "unsupported metadata is not losslessly represented"
        );
        scalar(1, u64::from(self.deleted), out);
        scalar(3, u64::from(self.non_indexable), out);
    }
}

impl Reverse for KeyValue {
    fn write_fields(&self, out: &mut Vec<u8>) {
        bytes(1, &self.key, out);
        bytes(2, &self.value, out);
        message(3, &self.metadata, out);
    }
}

impl Reverse for SetRequest {
    fn write_fields(&self, out: &mut Vec<u8>) {
        for kv in &self.kvs {
            delimited(1, &kv.reverse(), out);
        }
        scalar(2, u64::from(self.no_wait), out);
    }
}

impl Reverse for VerifiableSetRequest {
    fn write_fields(&self, out: &mut Vec<u8>) {
        delimited(1, &self.set_request.reverse(), out);
        scalar(2, self.prove_since_tx, out);
    }
}

impl Reverse for Signature {
    fn write_fields(&self, out: &mut Vec<u8>) {
        bytes(1, &self.public_key, out);
        bytes(2, &self.signature, out);
    }
}

impl Reverse for ImmutableState {
    fn write_fields(&self, out: &mut Vec<u8>) {
        bytes(1, self.db.as_bytes(), out);
        scalar(2, self.tx_id, out);
        bytes(3, &self.tx_hash, out);
        message(4, &self.signature, out);
    }
}

impl Reverse for TxHeader {
    fn write_fields(&self, out: &mut Vec<u8>) {
        scalar(1, self.id, out);
        bytes(2, &self.prev_alh, out);
        scalar(3, self.ts as u64, out);
        scalar(4, i64::from(self.nentries) as u64, out);
        bytes(5, &self.e_h, out);
        scalar(6, self.bl_tx_id, out);
        bytes(7, &self.bl_root, out);
        scalar(8, i64::from(self.version) as u64, out);
        if let Some(metadata) = &self.metadata {
            delimited(9, metadata, out);
        }
    }
}

impl Reverse for TxEntry {
    fn write_fields(&self, out: &mut Vec<u8>) {
        bytes(1, &self.key, out);
        bytes(2, &self.h_value, out);
        scalar(3, i64::from(self.v_len) as u64, out);
        message(4, &self.metadata, out);
        bytes(5, &self.value, out);
    }
}

impl Reverse for Tx {
    fn write_fields(&self, out: &mut Vec<u8>) {
        message(1, &self.header, out);
        for entry in &self.entries {
            delimited(2, &entry.reverse(), out);
        }
    }
}

impl Reverse for LinearProof {
    fn write_fields(&self, out: &mut Vec<u8>) {
        scalar(1, self.source_tx_id, out);
        scalar(2, self.target_tx_id, out);
        repeated_bytes(3, &self.terms, out);
    }
}

impl Reverse for InclusionProof {
    fn write_fields(&self, out: &mut Vec<u8>) {
        scalar(1, i64::from(self.leaf) as u64, out);
        scalar(2, i64::from(self.width) as u64, out);
        repeated_bytes(3, &self.terms, out);
    }
}

impl Reverse for LinearAdvanceProof {
    fn write_fields(&self, out: &mut Vec<u8>) {
        repeated_bytes(1, &self.linear_proof_terms, out);
        for proof in &self.inclusion_proofs {
            delimited(2, &proof.reverse(), out);
        }
    }
}

impl Reverse for DualProof {
    fn write_fields(&self, out: &mut Vec<u8>) {
        message(1, &self.source_tx_header, out);
        message(2, &self.target_tx_header, out);
        repeated_bytes(3, &self.inclusion_proof, out);
        repeated_bytes(4, &self.consistency_proof, out);
        bytes(5, &self.target_bl_tx_alh, out);
        repeated_bytes(6, &self.last_inclusion_proof, out);
        message(7, &self.linear_proof, out);
        message(8, &self.linear_advance_proof, out);
    }
}

impl Reverse for VerifiableTx {
    fn write_fields(&self, out: &mut Vec<u8>) {
        message(1, &self.tx, out);
        message(2, &self.dual_proof, out);
        message(3, &self.signature, out);
    }
}

// A separate wire walker extracts upstream submessage bytes without calling
// the production message or wire decoders. Panics diagnose corrupt fixtures.
#[derive(Debug)]
struct Field<'a> {
    tag: u32,
    raw: &'a [u8],
    body: Option<&'a [u8]>,
    integer: Option<u64>,
}

fn read_uint(input: &[u8], cursor: &mut usize) -> u64 {
    let mut value = 0;
    for shift in (0..=63).step_by(7) {
        let byte = input[*cursor];
        *cursor += 1;
        assert!(shift != 63 || byte & 127 <= 1);
        value |= u64::from(byte & 127) << shift;
        if byte < 128 {
            return value;
        }
    }
    panic!("invalid fixture varint");
}

fn fields(input: &[u8]) -> Vec<Field<'_>> {
    let mut cursor = 0;
    let mut out = Vec::new();
    while cursor < input.len() {
        let start = cursor;
        let key = read_uint(input, &mut cursor);
        let tag = u32::try_from(key / 8).unwrap();
        assert_ne!(tag, 0);
        let mut integer = None;
        let body = match key % 8 {
            0 => {
                integer = Some(read_uint(input, &mut cursor));
                None
            }
            1 => {
                cursor += 8;
                None
            }
            2 => {
                let length = usize::try_from(read_uint(input, &mut cursor)).unwrap();
                let body = &input[cursor..cursor + length];
                cursor += length;
                Some(body)
            }
            5 => {
                cursor += 4;
                None
            }
            _ => panic!("unsupported fixture wire type"),
        };
        out.push(Field {
            tag,
            raw: &input[start..cursor],
            body,
            integer,
        });
    }
    out
}

fn field(input: &[u8], wanted: u32) -> &[u8] {
    fields(input)
        .into_iter()
        .find(|field| field.tag == wanted)
        .unwrap()
        .body
        .unwrap()
}

// Request messages have no production decoder. This independent fixture
// reader lets the production request encoders be checked against requests
// actually accepted by the pinned server, including nested codec values.
fn read_set_request(wire: &[u8]) -> SetRequest {
    let mut request = SetRequest::default();
    for item in fields(wire) {
        match item.tag {
            1 => request
                .kvs
                .push(KeyValue::decode(item.body.unwrap()).unwrap()),
            2 => request.no_wait = item.integer.unwrap() != 0,
            _ => panic!("unexpected captured SetRequest field {}", item.tag),
        }
    }
    request
}

fn read_verifiable_set_request(wire: &[u8]) -> VerifiableSetRequest {
    let mut request = VerifiableSetRequest {
        set_request: read_set_request(field(wire, 1)),
        prove_since_tx: 0,
    };
    for item in fields(wire) {
        match item.tag {
            1 => assert!(item.body.is_some()),
            2 => request.prove_since_tx = item.integer.unwrap(),
            _ => panic!(
                "unexpected captured VerifiableSetRequest field {}",
                item.tag
            ),
        }
    }
    request
}

fn check<T: Debug + PartialEq + Reverse>(wire: &[u8], decode: fn(&[u8]) -> Result<T>) {
    let decoded = decode(wire).unwrap();
    let encoded = decoded.reverse();
    assert_eq!(
        encoded,
        wire,
        "upstream-byte mismatch for {}",
        core::any::type_name::<T>()
    );
    assert_eq!(decode(&encoded).unwrap(), decoded);
}

fn check_transaction(wire: &[u8], counts: &mut BTreeMap<&'static str, usize>) {
    fn count(counts: &mut BTreeMap<&'static str, usize>, name: &'static str) {
        *counts.entry(name).or_default() += 1;
    }

    check(wire, VerifiableTx::decode);
    count(counts, "VerifiableTx");
    check(field(wire, 3), Signature::decode);
    count(counts, "Signature");

    let tx = field(wire, 1);
    check(tx, Tx::decode);
    count(counts, "Tx");
    check(field(tx, 1), TxHeader::decode);
    count(counts, "TxHeader");
    for entry in fields(tx).into_iter().filter(|field| field.tag == 2) {
        check(entry.body.unwrap(), TxEntry::decode);
        count(counts, "TxEntry");
    }

    let dual = field(wire, 2);
    check(dual, DualProof::decode);
    count(counts, "DualProof");
    for tag in [1, 2] {
        check(field(dual, tag), TxHeader::decode);
        count(counts, "TxHeader");
    }
    check(field(dual, 7), LinearProof::decode);
    count(counts, "LinearProof");
    for advance in fields(dual).into_iter().filter(|item| item.tag == 8) {
        let advance = advance.body.unwrap();
        check(advance, LinearAdvanceProof::decode);
        count(counts, "LinearAdvanceProof");
        for proof in fields(advance).into_iter().filter(|item| item.tag == 2) {
            check(proof.body.unwrap(), InclusionProof::decode);
            count(counts, "AdvanceInclusionProof");
        }
    }
}

#[test]
fn every_captured_transaction_submessage_roundtrips_to_upstream_bytes() {
    let mut counts = BTreeMap::new();
    for width in WIDTHS {
        check_transaction(&load(&format!("tx_w{width:04}.pb")), &mut counts);
        let inclusion = load(&format!("inclusion_v1_w{width:04}.bin"));
        check_transaction(field(&inclusion, 2), &mut counts);
    }
    for source in 1..=12 {
        let dual = load(&format!("dual_v1_{source:04}_0028.bin"));
        check_transaction(field(&dual, 2), &mut counts);
    }
    assert_eq!(
        counts,
        BTreeMap::from([
            ("VerifiableTx", 68),
            ("Signature", 68),
            ("Tx", 68),
            ("TxHeader", 204),
            ("TxEntry", 22_508),
            ("DualProof", 68),
            ("LinearProof", 68),
        ])
    );
}

#[test]
fn captured_states_roundtrip_the_explicit_supported_field_projection() {
    for width in WIDTHS {
        let wire = load(&format!("state_v1_w{width:04}.bin"));
        let original = ImmutableState::decode(&wire).unwrap();
        let mut projected = Vec::new();
        let mut omitted = Vec::new();
        for field in fields(&wire) {
            if field.tag <= 4 {
                projected.extend_from_slice(field.raw);
            } else {
                omitted.push(field.tag);
            }
        }
        assert_eq!(
            omitted,
            [5, 6],
            "only unsigned precommitted fields are omitted"
        );
        check(&projected, ImmutableState::decode);
        assert_eq!(ImmutableState::decode(&projected).unwrap(), original);
        check(field(&wire, 4), Signature::decode);
    }
}

#[test]
fn all_captured_inclusion_messages_roundtrip_to_upstream_bytes() {
    for width in WIDTHS {
        let wire = load(&format!("inclusion_v1_w{width:04}.bin"));
        check(field(&wire, 3), InclusionProof::decode);
    }
    for source in 1..=12 {
        let wire = load(&format!("dual_v1_{source:04}_0028.bin"));
        check(field(&wire, 3), InclusionProof::decode);
    }
}

#[test]
fn supplemental_request_codecs_reproduce_live_emitted_bytes() {
    use smallaios_security::sha2::sha256;

    let mut metadata_messages = 0;
    let mut nonzero_prove_since = 0;
    for case in ["plain", "empty_metadata", "non_indexable"] {
        let wire = load_from("codec_vectors", &format!("{case}_request.pb"));
        let request = read_verifiable_set_request(&wire);
        assert_eq!(request.encode(), wire, "VerifiableSetRequest: {case}");
        assert_eq!(
            request.reverse(),
            wire,
            "independent request encoding: {case}"
        );
        assert_eq!(read_verifiable_set_request(&request.encode()), request);
        nonzero_prove_since += usize::from(request.prove_since_tx != 0);

        let set_wire = field(&wire, 1);
        let mut encoded_set = Vec::new();
        request.set_request.encode(&mut encoded_set);
        assert_eq!(encoded_set, set_wire, "SetRequest: {case}");
        assert_eq!(read_set_request(&encoded_set), request.set_request);
        for kv_wire in fields(set_wire).into_iter().filter(|item| item.tag == 1) {
            let kv_wire = kv_wire.body.unwrap();
            check(kv_wire, KeyValue::decode);
            let kv = KeyValue::decode(kv_wire).unwrap();
            let mut encoded_kv = Vec::new();
            kv.encode(&mut encoded_kv);
            assert_eq!(encoded_kv, kv_wire, "KeyValue: {case}");
            if let Some(metadata) = &kv.metadata {
                metadata_messages += 1;
                let metadata_wire = field(kv_wire, 3);
                check(metadata_wire, KVMetadata::decode);
                let mut encoded_metadata = Vec::new();
                metadata.encode(&mut encoded_metadata);
                assert_eq!(encoded_metadata, metadata_wire, "KVMetadata: {case}");
            }
            match case {
                "plain" => assert!(kv.metadata.is_none()),
                "empty_metadata" => assert_eq!(kv.metadata, Some(KVMetadata::default())),
                "non_indexable" => assert!(kv.metadata.as_ref().unwrap().non_indexable),
                _ => unreachable!(),
            }
        }

        // Server acceptance alone does not establish which key/value was
        // stored: bind the request to the returned store entry bytes and
        // SHA-256(value-prefix || value), independently of the codec encoder.
        let response = load_from("codec_vectors", &format!("{case}_response.pb"));
        check_transaction(&response, &mut BTreeMap::new());
        let transaction = VerifiableTx::decode(&response).unwrap().tx.unwrap();
        assert_eq!(transaction.entries.len(), request.set_request.kvs.len());
        for kv in &request.set_request.kvs {
            let mut encoded_key = vec![0];
            encoded_key.extend_from_slice(&kv.key);
            let entry = transaction
                .entries
                .iter()
                .find(|entry| entry.key == encoded_key)
                .unwrap();
            let mut encoded_value = vec![0];
            encoded_value.extend_from_slice(&kv.value);
            assert_eq!(entry.h_value, sha256(&encoded_value));
            assert_eq!(entry.v_len as usize, encoded_value.len());
            assert_eq!(
                entry
                    .metadata
                    .as_ref()
                    .map(|metadata| metadata.non_indexable)
                    .unwrap_or(false),
                kv.metadata
                    .as_ref()
                    .map(|metadata| metadata.non_indexable)
                    .unwrap_or(false)
            );
        }
    }
    assert!(
        metadata_messages >= 2,
        "both empty and non-default metadata captured"
    );
    assert!(nonzero_prove_since > 0, "request field 2 has live coverage");
}

#[test]
fn supplemental_codec_capture_checksums_match_manifest() {
    let manifest = String::from_utf8(load_from("codec_vectors", "SHA256SUMS")).unwrap();
    let mut names = std::collections::BTreeSet::new();
    for line in manifest.lines() {
        let (expected, name) = line.split_once("  ").unwrap();
        let digest = smallaios_security::sha2::sha256(&load_from("codec_vectors", name));
        let actual: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(actual, expected, "supplemental fixture changed: {name}");
        assert!(names.insert(name));
    }
    for case in ["plain", "empty_metadata", "non_indexable"] {
        for suffix in ["request", "response", "state"] {
            assert!(names.contains(format!("{case}_{suffix}.pb").as_str()));
        }
    }
    assert_eq!(names.len(), 9);
}

#[test]
fn live_linear_advance_messages_roundtrip_to_upstream_bytes() {
    let cases = String::from_utf8(load_from("advance_vectors", "PROOF_CASES.tsv")).unwrap();
    let mut counts = BTreeMap::new();
    for case in cases.lines().skip(1) {
        let columns: Vec<_> = case.split('\t').collect();
        assert_eq!(columns.len(), 7);
        let wire = load_from("advance_vectors", columns[6]);
        check_transaction(&wire, &mut counts);
        let response = VerifiableTx::decode(&wire).unwrap();
        let proof = response.dual_proof.unwrap();
        assert_eq!(proof.source_tx_header.unwrap().id.to_string(), columns[0]);
        assert_eq!(proof.target_tx_header.unwrap().id.to_string(), columns[1]);
        let terms: usize = columns[4].parse().unwrap();
        let inclusions: usize = columns[5].parse().unwrap();
        if terms == 0 {
            assert!(proof.linear_advance_proof.is_none());
        } else {
            let advance = proof.linear_advance_proof.unwrap();
            assert_eq!(advance.linear_proof_terms.len(), terms);
            assert_eq!(advance.inclusion_proofs.len(), inclusions);
        }
    }
    assert_eq!(counts["VerifiableTx"], 16);
    assert_eq!(counts["LinearAdvanceProof"], 5);
    assert_eq!(counts["AdvanceInclusionProof"], 31);
}

#[test]
fn independently_constructed_linear_advance_preserves_terms_and_nested_defaults() {
    // Protocol-shaped synthetic data, not a live-server fixture. Each
    // inclusion path deliberately omits leaf/width, as allowed on this wire.
    let terms = [vec![0x11; 32], vec![0x22; 32], vec![0x33; 32]];
    let mut wire = Vec::new();
    for term in &terms {
        delimited(1, term, &mut wire);
    }
    for path in [&terms[..1], &terms[1..]] {
        let mut nested = Vec::new();
        repeated_bytes(3, path, &mut nested);
        delimited(2, &nested, &mut wire);
    }
    check(&wire, LinearAdvanceProof::decode);
    let decoded = LinearAdvanceProof::decode(&wire).unwrap();
    assert_eq!(decoded.linear_proof_terms, terms);
    assert_eq!(decoded.inclusion_proofs.len(), 2);
    assert_eq!(decoded.inclusion_proofs[0].terms, terms[..1]);
    assert_eq!(decoded.inclusion_proofs[1].terms, terms[1..]);
    assert!(decoded
        .inclusion_proofs
        .iter()
        .all(|proof| proof.leaf == 0 && proof.width == 0));
    let mut dual = Vec::new();
    delimited(8, &wire, &mut dual);
    assert_eq!(
        DualProof::decode(&dual).unwrap().linear_advance_proof,
        Some(decoded)
    );
    check(&dual, DualProof::decode);
}

#[test]
fn linear_advance_rejects_truncated_or_oversized_nested_fields() {
    for malformed in [&[0x0a, 0x20][..], &[0x12, 0x02, 0x1a, 0x20]] {
        assert!(LinearAdvanceProof::decode(malformed).is_err());
        let mut dual = Vec::new();
        delimited(8, malformed, &mut dual);
        assert!(DualProof::decode(&dual).is_err());
    }
    let mut oversized = vec![0x0a];
    uint(65_537, &mut oversized);
    oversized.resize(oversized.len() + 65_537, 0);
    assert!(LinearAdvanceProof::decode(&oversized).is_err());
}
