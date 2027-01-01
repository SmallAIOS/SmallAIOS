// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Mock transport tests for the bounded supplemental read. The partial-index
//! proof is synthetic, not a captured live-server proof. Authenticated endpoint
//! ALHs are supplied separately, as signature verification is the caller's job.

use smallaios_audit_export::immudb::client::{
    method, ClientError, ImmudbClient, RetryClass, VerificationStage,
};
use smallaios_audit_export::immudb::schema::{
    DualProof, LinearAdvanceProof, LinearProof, TxHeader, VerifiableTx,
};
use smallaios_audit_export::immudb::state::{PersistedState, StateStore, StateStoreError};
use smallaios_audit_export::immudb::transport::{
    GrpcTransport, Header, TransportError, UnaryResponse,
};
use smallaios_audit_export::immudb::verify::{
    merkle_branch, merkle_leaf, recompute_alh, VerifyError,
};
use smallaios_audit_export::immudb::WireError;
use smallaios_security::sha2::sha256;

type Digest = [u8; 32];

#[derive(Default)]
struct UnusedStore;

impl StateStore for UnusedStore {
    fn load(&self) -> Result<Option<PersistedState>, StateStoreError> {
        panic!("proof verification must not load persisted state")
    }

    fn save(&mut self, _: &PersistedState) -> Result<(), StateStoreError> {
        panic!("a supplemental read must not persist state")
    }
}

#[derive(Default)]
struct MockTransport {
    response: Option<Result<UnaryResponse, TransportError>>,
    requests: Vec<(String, Vec<Header>, Vec<u8>)>,
}

impl GrpcTransport for MockTransport {
    fn unary_call(
        &mut self,
        full_method: &str,
        headers: &[Header],
        body: &[u8],
    ) -> Result<UnaryResponse, TransportError> {
        self.requests
            .push((full_method.into(), headers.to_vec(), body.to_vec()));
        self.response
            .take()
            .expect("unexpected RPC or more than one supplemental request")
    }
}

fn frame(body: &[u8]) -> Vec<u8> {
    let mut framed = vec![0];
    framed.extend_from_slice(&(body.len() as u32).to_be_bytes());
    framed.extend_from_slice(body);
    framed
}

fn response(body: &[u8]) -> UnaryResponse {
    UnaryResponse {
        initial_headers: vec![Header::new(":status", "200")],
        body: frame(body),
        trailers: vec![Header::new("grpc-status", "0")],
    }
}

// Test-only encoder independent of the production protobuf writer.
fn varint(mut value: u64, bytes: &mut Vec<u8>) {
    while value > 127 {
        bytes.push((value as u8 & 127) | 128);
        value >>= 7;
    }
    bytes.push(value as u8);
}

fn bytes_field(tag: u8, field: &[u8]) -> Vec<u8> {
    let mut bytes = vec![(tag << 3) | 2];
    varint(field.len() as u64, &mut bytes);
    bytes.extend_from_slice(field);
    bytes
}

fn bridge_body(bridge: &LinearProof) -> Vec<u8> {
    let mut linear = vec![8];
    varint(bridge.source_tx_id, &mut linear);
    linear.push(16);
    varint(bridge.target_tx_id, &mut linear);
    for term in &bridge.terms {
        linear.extend(bytes_field(3, term));
    }
    // Only the linear proof is consumed; unrelated returned headers/signature
    // are deliberately absent and cannot become new trust anchors.
    bytes_field(2, &bytes_field(7, &linear))
}

fn header(id: u64, previous: &Digest, tree_id: u64, root: &Digest) -> TxHeader {
    TxHeader {
        id,
        prev_alh: previous.to_vec(),
        ts: 1_700_000_000 + id as i64,
        nentries: 1,
        e_h: sha256(&id.to_be_bytes()).to_vec(),
        bl_tx_id: tree_id,
        bl_root: root.to_vec(),
        version: 1,
        metadata: None,
    }
}

fn inner_hash(header: &TxHeader) -> Digest {
    let mut data = Vec::new();
    data.extend_from_slice(&header.ts.to_be_bytes());
    data.extend_from_slice(&1u16.to_be_bytes());
    data.extend_from_slice(&0u16.to_be_bytes());
    data.extend_from_slice(&(header.nentries as u32).to_be_bytes());
    data.extend_from_slice(&header.e_h);
    data.extend_from_slice(&header.bl_tx_id.to_be_bytes());
    data.extend_from_slice(&header.bl_root);
    sha256(&data)
}

fn proof_fixture(partial_indexing: bool) -> (DualProof, Digest, Digest, LinearProof) {
    let genesis = header(1, &sha256(&[]), 0, &[0; 32]);
    let genesis_alh = recompute_alh(&genesis).unwrap();
    let old_root = merkle_leaf(&genesis_alh);
    let mut headers = vec![genesis];
    let mut alhs = vec![genesis_alh];
    for id in 2..=4 {
        let next = header(id, alhs.last().unwrap(), 1, &old_root);
        alhs.push(recompute_alh(&next).unwrap());
        headers.push(next);
    }
    let source_alh = alhs[3];
    let leaf2 = merkle_leaf(&alhs[1]);
    let new_root = if partial_indexing {
        merkle_branch(&old_root, &leaf2)
    } else {
        old_root
    };
    let tree_id = if partial_indexing { 2 } else { 1 };
    let target = header(5, &source_alh, tree_id, &new_root);
    let target_alh = recompute_alh(&target).unwrap();
    let linear = LinearProof {
        source_tx_id: 4,
        target_tx_id: 5,
        terms: vec![source_alh.to_vec(), inner_hash(&target).to_vec()],
    };
    let bridge = LinearProof {
        source_tx_id: 2,
        target_tx_id: 4,
        terms: vec![
            alhs[1].to_vec(),
            inner_hash(&headers[2]).to_vec(),
            inner_hash(&headers[3]).to_vec(),
        ],
    };
    (
        DualProof {
            source_tx_header: Some(headers.pop().unwrap()),
            target_tx_header: Some(target),
            consistency_proof: if partial_indexing {
                vec![old_root.to_vec(), leaf2.to_vec()]
            } else {
                Vec::new()
            },
            target_bl_tx_alh: alhs[tree_id as usize - 1].to_vec(),
            last_inclusion_proof: if partial_indexing {
                vec![old_root.to_vec()]
            } else {
                Vec::new()
            },
            linear_proof: Some(linear),
            ..DualProof::default()
        },
        source_alh,
        target_alh,
        bridge,
    )
}

fn run_verification(
    proof: &DualProof,
    source: u64,
    target: u64,
    source_alh: &Digest,
    target_alh: &Digest,
    reply: Option<Result<UnaryResponse, TransportError>>,
) -> (Result<(), ClientError>, MockTransport) {
    let mut transport = MockTransport {
        response: reply,
        ..MockTransport::default()
    };
    let mut store = UnusedStore;
    let mut client = ImmudbClient::new(
        &mut transport,
        &mut store,
        "test-token".into(),
        "audit-db".into(),
    );
    let result = client.verify_consistency(proof, source, target, source_alh, target_alh);
    (result, transport)
}

#[test]
fn historical_rpc_uses_exact_pinned_wire_shape_and_existing_metadata() {
    // Direct uint64 tags 1/2, including multi-byte boundaries and u64::MAX.
    for (tx, since, wire) in [
        (4, 2, vec![8, 4, 16, 2]),
        (300, 128, vec![8, 172, 2, 16, 128, 1]),
        (0, 0, vec![8, 0, 16, 0]),
        (
            u64::MAX,
            u64::MAX,
            vec![
                8, 255, 255, 255, 255, 255, 255, 255, 255, 255, 1, 16, 255, 255, 255, 255, 255,
                255, 255, 255, 255, 1,
            ],
        ),
    ] {
        let captured = include_bytes!("advance_vectors/anchor_tx_0004.pb");
        let expected = VerifiableTx::decode(captured).unwrap();
        let mut transport = MockTransport {
            response: Some(Ok(response(captured))),
            ..MockTransport::default()
        };
        let mut store = UnusedStore;
        let mut client = ImmudbClient::new(
            &mut transport,
            &mut store,
            "test-token".into(),
            "audit-db".into(),
        );
        assert_eq!(client.verifiable_tx_by_id(tx, since), Ok(expected));
        assert_eq!(transport.requests.len(), 1);
        let (method_name, headers, body) = &transport.requests[0];
        assert_eq!(method_name, method::VERIFIABLE_TX_BY_ID);
        assert_eq!(body, &frame(&wire));
        assert_eq!(
            headers,
            &vec![
                Header::new("content-type", "application/grpc+proto"),
                Header::new("te", "trailers"),
                Header::new(
                    "user-agent",
                    format!("smallaios-audit-export/{}", smallaios_audit_export::VERSION),
                ),
                Header::new("authorization", "Bearer test-token"),
                Header::new("grpc-metadata-immudb-database", "audit-db"),
            ]
        );
    }
}

#[test]
fn historical_rpc_omits_empty_auth_and_database() {
    let mut transport = MockTransport {
        response: Some(Ok(response(&[]))),
        ..MockTransport::default()
    };
    let mut store = UnusedStore;
    let mut client = ImmudbClient::new(&mut transport, &mut store, String::new(), String::new());
    client.verifiable_tx_by_id(1, 0).unwrap();
    assert_eq!(transport.requests[0].1.len(), 3);
}

#[test]
fn valid_bridge_uses_one_read_and_never_persists_state() {
    let (proof, source, target, bridge) = proof_fixture(true);
    let (result, transport) = run_verification(
        &proof,
        4,
        5,
        &source,
        &target,
        Some(Ok(response(&bridge_body(&bridge)))),
    );
    assert_eq!(result, Ok(()));
    assert_eq!(transport.requests.len(), 1);
    assert_eq!(transport.requests[0].0, method::VERIFIABLE_TX_BY_ID);
    assert_eq!(transport.requests[0].2, vec![0, 0, 0, 0, 4, 8, 4, 16, 2]);
}

#[test]
fn complete_proof_needs_no_rpc_or_state_access() {
    let (proof, source, target, _) = proof_fixture(false);
    let (result, transport) = run_verification(&proof, 4, 5, &source, &target, None);
    assert_eq!(result, Ok(()));
    assert!(transport.requests.is_empty());
}

#[test]
fn caller_endpoint_mismatches_cannot_trigger_a_read() {
    let (proof, source, target, _) = proof_fixture(true);
    for (source_id, target_id, old, new) in [
        (3, 5, source, target),
        (4, 6, source, target),
        (4, 5, [0; 32], target),
        (4, 5, source, [0; 32]),
    ] {
        let (result, transport) = run_verification(&proof, source_id, target_id, &old, &new, None);
        assert_eq!(
            result,
            Err(ClientError::VerificationAt {
                stage: VerificationStage::Consistency,
                error: VerifyError::Mismatch
            })
        );
        assert!(transport.requests.is_empty());
    }
}

#[test]
fn malformed_local_proof_sections_cannot_trigger_a_read() {
    type Mutation = fn(&mut DualProof);
    let cases: &[(Mutation, VerifyError)] = &[
        (|p| p.source_tx_header = None, VerifyError::MissingField),
        (|p| p.target_tx_header = None, VerifyError::MissingField),
        (
            |p| p.source_tx_header.as_mut().unwrap().ts += 1,
            VerifyError::Mismatch,
        ),
        (
            |p| p.target_tx_header.as_mut().unwrap().bl_tx_id += 1,
            VerifyError::Mismatch,
        ),
        (
            |p| p.inclusion_proof.push(vec![0; 32]),
            VerifyError::Malformed,
        ),
        (|p| p.consistency_proof[1][0] ^= 1, VerifyError::Mismatch),
        (|p| p.target_bl_tx_alh[0] ^= 1, VerifyError::Mismatch),
        (|p| p.last_inclusion_proof[0][0] ^= 1, VerifyError::Mismatch),
        (|p| p.linear_proof = None, VerifyError::MissingField),
        (
            |p| p.linear_proof.as_mut().unwrap().target_tx_id += 1,
            VerifyError::Mismatch,
        ),
        (
            |p| p.linear_proof.as_mut().unwrap().terms[1][0] ^= 1,
            VerifyError::Mismatch,
        ),
        (
            |p| {
                p.linear_proof.as_mut().unwrap().terms.pop();
            },
            VerifyError::Malformed,
        ),
        (
            |p| {
                p.linear_advance_proof = Some(LinearAdvanceProof {
                    linear_proof_terms: vec![vec![0; 32]],
                    inclusion_proofs: Vec::new(),
                })
            },
            VerifyError::Malformed,
        ),
    ];
    for (index, (mutate, error)) in cases.iter().enumerate() {
        let (mut proof, source, target, _) = proof_fixture(true);
        mutate(&mut proof);
        let (result, transport) = run_verification(&proof, 4, 5, &source, &target, None);
        assert_eq!(
            result,
            Err(ClientError::VerificationAt {
                stage: VerificationStage::Consistency,
                error: *error
            }),
            "case {index}"
        );
        assert!(transport.requests.is_empty());
    }
}

#[test]
fn missing_response_proof_or_linear_section_fails_without_retry() {
    let (proof, source, target, _) = proof_fixture(true);
    for body in [Vec::new(), bytes_field(2, &[])] {
        let (result, transport) =
            run_verification(&proof, 4, 5, &source, &target, Some(Ok(response(&body))));
        assert_eq!(
            result,
            Err(ClientError::VerificationAt {
                stage: VerificationStage::Consistency,
                error: VerifyError::MissingField
            })
        );
        assert_eq!(transport.requests.len(), 1);
    }
}

#[test]
fn bridge_ids_and_every_term_are_bound_to_original_endpoints() {
    let (proof, source, target, bridge) = proof_fixture(true);
    let mut mutations = Vec::new();
    for ids in [
        (1, 4),
        (3, 4),
        (2, 3),
        (2, 5),
        (4, 2),
        (0, 4),
        (2, u64::MAX),
    ] {
        let mut altered = bridge.clone();
        altered.source_tx_id = ids.0;
        altered.target_tx_id = ids.1;
        mutations.push((altered, VerifyError::Mismatch));
    }
    for index in 0..bridge.terms.len() {
        let mut altered = bridge.clone();
        altered.terms[index][0] ^= 1;
        mutations.push((altered, VerifyError::Mismatch));
        let mut altered = bridge.clone();
        altered.terms[index].pop();
        mutations.push((altered, VerifyError::Malformed));
    }
    let mut missing = bridge.clone();
    missing.terms.pop();
    mutations.push((missing, VerifyError::Malformed));
    let mut extra = bridge;
    extra.terms.push(vec![0; 32]);
    mutations.push((extra, VerifyError::Malformed));
    for (index, (altered, error)) in mutations.iter().enumerate() {
        let (result, transport) = run_verification(
            &proof,
            4,
            5,
            &source,
            &target,
            Some(Ok(response(&bridge_body(altered)))),
        );
        assert_eq!(
            result,
            Err(ClientError::VerificationAt {
                stage: VerificationStage::Consistency,
                error: *error
            }),
            "case {index}"
        );
        assert_eq!(transport.requests.len(), 1);
    }
}

#[test]
fn supplemental_response_requires_exactly_one_uncompressed_complete_message() {
    let (proof, source, target, bridge) = proof_fixture(true);
    let valid = response(&bridge_body(&bridge));
    let mut compressed = valid.body.clone();
    compressed[0] = 1;
    let mut truncated = valid.body.clone();
    truncated.pop();
    let mut junk = valid.body.clone();
    junk.push(0);
    let mut second_message = valid.body.clone();
    second_message.extend_from_slice(&frame(&[]));
    for (body, error) in [
        (vec![0; 4], ClientError::Wire(WireError::Truncated)),
        (compressed, ClientError::Wire(WireError::OversizedField)),
        (truncated, ClientError::Wire(WireError::Truncated)),
        (junk, ClientError::Wire(WireError::OversizedField)),
        (second_message, ClientError::Wire(WireError::OversizedField)),
        (
            frame(&[0x12, 0x80]),
            ClientError::WireAt {
                error: WireError::Truncated,
                byte_offset: 2,
            },
        ),
    ] {
        let mut reply = valid.clone();
        reply.body = body;
        let (result, transport) = run_verification(&proof, 4, 5, &source, &target, Some(Ok(reply)));
        assert_eq!(result, Err(error));
        assert_eq!(transport.requests.len(), 1);
    }
}

#[test]
fn supplemental_transport_and_grpc_errors_propagate_without_retry() {
    let (proof, source, target, _) = proof_fixture(true);
    for error in [
        TransportError::TlsHandshake,
        TransportError::Timeout,
        TransportError::Http2,
    ] {
        let (result, transport) =
            run_verification(&proof, 4, 5, &source, &target, Some(Err(error)));
        assert_eq!(result, Err(ClientError::Transport(error)));
        assert_eq!(transport.requests.len(), 1);
    }
    for (status, class) in [
        (14, RetryClass::Retry),
        (16, RetryClass::HaltWithAudit),
        (2, RetryClass::HardFail),
    ] {
        let reply = UnaryResponse {
            trailers: vec![Header::new("grpc-status", status.to_string())],
            ..UnaryResponse::default()
        };
        let (result, transport) = run_verification(&proof, 4, 5, &source, &target, Some(Ok(reply)));
        assert_eq!(
            result,
            Err(ClientError::Grpc {
                status,
                class,
                message: None
            })
        );
        assert_eq!(transport.requests.len(), 1);
    }
}
