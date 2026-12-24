// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Capture pinned immudb response bytes using SmallAIOS's Rust TLS/gRPC client.
//! Usage: cargo run -p smallaios-container --features audit-export \
//! --example gen-audit-fixtures -- HOST PORT CA_PEM OUTPUT_DIRECTORY
//! Optional native-only IMMUDB_FIXTURE_CA_PIN pins the provided trust-anchor
//! certificate DER (64 hex characters); never derive this pin from the peer.

extern crate alloc;

#[allow(dead_code)]
#[path = "../../../container/src/audit_export_runtime/transport.rs"]
mod transport;

use smallaios_audit_export::immudb::{
    client::ImmudbClient,
    schema::{ImmutableState, KVMetadata, KeyValue, VerifiableTx},
    state::{PersistedState, StateStore, StateStoreError},
    transport::{GrpcTransport, Header, TransportError, UnaryResponse},
    verify::{verify_signed_state, verify_tx, VerifyError},
    wire::{
        decode_key, decode_len_delim, encode_key, encode_len_delim, encode_varint, skip_field,
        WireType,
    },
};
use smallaios_tls_client::{
    cert::verify::TrustStoreVerifier, handshake::driver::ClientConfig, std_io::TcpTlsStream,
    trust::TrustStore,
};
use std::{
    io::{self, Read, Write},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

enum LiveStream {
    Native(TcpTlsStream),
    OpenSsl {
        process: Child,
        input: ChildStdin,
        output: ChildStdout,
    },
}

struct Recorder<T> {
    inner: T,
    last_body: Vec<u8>,
    last_set_request: Vec<u8>,
}

impl<T: GrpcTransport> GrpcTransport for Recorder<T> {
    fn unary_call(
        &mut self,
        method: &str,
        headers: &[Header],
        body: &[u8],
    ) -> Result<UnaryResponse, TransportError> {
        let response = self.inner.unary_call(method, headers, body)?;
        self.last_body = response.body.clone();
        // Keep only the explicitly scoped, nonsecret write request. Never
        // persist Login bodies, bearer tokens, or authentication headers.
        if method == "/immudb.schema.ImmuService/VerifiableSet" {
            self.last_set_request = body.to_vec();
        }
        Ok(response)
    }
}

#[derive(Default)]
struct MemoryStore;
impl StateStore for MemoryStore {
    fn load(&self) -> Result<Option<PersistedState>, StateStoreError> {
        Ok(None)
    }
    fn save(&mut self, _: &PersistedState) -> Result<(), StateStoreError> {
        Ok(())
    }
}

impl Read for LiveStream {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Native(stream) => stream.read(bytes),
            Self::OpenSsl { output, .. } => output.read(bytes),
        }
    }
}

impl Write for LiveStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Native(stream) => stream.write(bytes),
            Self::OpenSsl { input, .. } => input.write(bytes),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Native(stream) => stream.flush(),
            Self::OpenSsl { input, .. } => input.flush(),
        }
    }
}

impl transport::TlsStreamLike for LiveStream {
    fn close(&mut self) -> io::Result<()> {
        match self {
            Self::Native(stream) => stream.close(),
            Self::OpenSsl { process, .. } => {
                process.kill()?;
                process.wait().map(|_| ())
            }
        }
    }
}

impl Drop for LiveStream {
    fn drop(&mut self) {
        if let Self::OpenSsl { process, .. } = self {
            let _ = process.kill();
            let _ = process.wait();
        }
    }
}

fn frame(body: &[u8]) -> Vec<u8> {
    let mut framed = vec![0];
    framed.extend_from_slice(&(body.len() as u32).to_be_bytes());
    framed.extend_from_slice(body);
    framed
}

fn field(tag: u32, body: &[u8], out: &mut Vec<u8>) {
    encode_key(tag, WireType::Len, out);
    encode_len_delim(body, out);
}

fn rpc(
    transport: &mut impl GrpcTransport,
    headers: &[Header],
    method: &str,
    body: &[u8],
) -> Vec<u8> {
    let response = transport
        .unary_call(
            &format!("/immudb.schema.ImmuService/{method}"),
            headers,
            &frame(body),
        )
        .unwrap_or_else(|error| panic!("{method} transport: {error:?}"));
    assert_eq!(
        response.grpc_status(),
        0,
        "{method} status: {:?}",
        response.trailers
    );
    assert!(
        response.body.len() >= 5 && response.body[0] == 0,
        "invalid gRPC prefix"
    );
    let length = u32::from_be_bytes(response.body[1..5].try_into().unwrap()) as usize;
    assert_eq!(response.body.len(), length + 5, "invalid gRPC length");
    response.body[5..].to_vec()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn save(output: &std::path::Path, manifest: &mut String, name: &str, bytes: &[u8]) {
    std::fs::write(output.join(name), bytes).expect("write raw response fixture");
    manifest.push_str(&format!(
        "{}  {name}\n",
        hex(&smallaios_security::sha2::sha256(bytes))
    ));
}

fn bytes_range(input: &[u8], wanted: u32) -> std::ops::Range<usize> {
    let mut cursor = 0;
    while cursor < input.len() {
        let (tag, kind) = decode_key(input, &mut cursor).unwrap();
        if tag == wanted && kind == WireType::Len {
            let length = decode_len_delim(input, &mut cursor, 32 * 1024 * 1024)
                .unwrap()
                .len();
            return cursor - length..cursor;
        }
        skip_field(input, &mut cursor, kind).unwrap();
    }
    panic!("missing field {wanted}");
}

fn capture_provenance(output: &std::path::Path, manifest: &str, pin: &[u8; 32], description: &str) {
    let backend = if std::env::var_os("IMMUDB_FIXTURE_OPENSSL").is_some() {
        "OpenSSL TLS 1.3 oracle (verified CA + hostname, ALPN h2); SmallAIOS Rust HTTP/2 + protobuf"
    } else {
        "SmallAIOS Rust TLS 1.3 + HTTP/2 + protobuf"
    };
    std::fs::write(output.join("SHA256SUMS"), manifest).unwrap();
    std::fs::write(output.join("PROVENANCE.txt"), format!(
        "immudb release: v1.11.0\nupstream commit: f07d3ac01c068e3d6e760afaaf1f1db20b36d0bc\nimage digest: sha256:460cb34bb0a690ee743336a174c59f2f24edf79dd00c26d936717495db32d1cf\ntransport: {backend}\ndatabase: defaultdb\nstate-signing key SHA-256 (uncompressed SEC1): {}\n{description}\n", hex(pin)
    )).unwrap();
}

fn capture_codec<T: GrpcTransport>(
    transport: &mut Recorder<T>,
    token: &str,
    output: &std::path::Path,
) {
    let mut store = MemoryStore;
    let initial = ImmudbClient::new(transport, &mut store, token.into(), "defaultdb".into())
        .current_state()
        .unwrap();
    assert_eq!(
        initial.tx_id, 0,
        "codec capture requires a new empty database"
    );
    let mut manifest = String::new();
    let mut previous = 0;
    let mut pin = [0; 32];
    for (name, metadata) in [
        ("plain", None),
        ("empty_metadata", Some(KVMetadata::default())),
        (
            "non_indexable",
            Some(KVMetadata {
                non_indexable: true,
                ..Default::default()
            }),
        ),
    ] {
        let kvs = vec![KeyValue {
            key: format!("codec/{name}").into_bytes(),
            value: format!("value/{name}").into_bytes(),
            metadata,
        }];
        let response = ImmudbClient::new(transport, &mut store, token.into(), "defaultdb".into())
            .verifiable_set(kvs, previous)
            .unwrap();
        save(
            output,
            &mut manifest,
            &format!("{name}_request.pb"),
            &transport.last_set_request[5..],
        );
        save(
            output,
            &mut manifest,
            &format!("{name}_response.pb"),
            &transport.last_body[5..],
        );
        let tx = response.tx.as_ref().unwrap();
        previous = tx.header.as_ref().unwrap().id;
        if name == "non_indexable" {
            assert_eq!(verify_tx(tx), Err(VerifyError::UnsupportedMetadata));
        } else {
            verify_tx(tx).expect("supported metadata transaction hash");
        }
        let state = ImmudbClient::new(transport, &mut store, token.into(), "defaultdb".into())
            .current_state()
            .unwrap();
        save(
            output,
            &mut manifest,
            &format!("{name}_state.pb"),
            &transport.last_body[5..],
        );
        pin = smallaios_security::sha2::sha256(&state.signature.as_ref().unwrap().public_key);
        verify_signed_state(&state, &pin).unwrap();
        eprintln!("captured codec case {name} tx={previous}");
    }
    capture_provenance(output, &manifest, &pin,
        "fixture format: 3 exact emitted VerifiableSetRequest bodies and 6 unmodified live protobuf response bodies, without gRPC prefix\nrequest cases: absent metadata; explicit empty metadata; non_indexable=true\nrequest proveSinceTx: 0, 1, 2 respectively\nnon_indexable case is codec-only: transaction verification deliberately returns UnsupportedMetadata\nno Login requests, tokens, headers, or private keys are recorded");
}

fn tx_request(id: u64, since: u64) -> Vec<u8> {
    let mut request = Vec::new();
    encode_key(1, WireType::Varint, &mut request);
    encode_varint(id, &mut request);
    encode_key(2, WireType::Varint, &mut request);
    encode_varint(since, &mut request);
    request
}

fn capture_advance<T: GrpcTransport>(
    transport: &mut Recorder<T>,
    headers: &[Header],
    output: &std::path::Path,
) {
    let mut manifest = String::new();
    let current_bytes = rpc(transport, headers, "CurrentState", &[]);
    save(
        output,
        &mut manifest,
        "current_state_0030.pb",
        &current_bytes,
    );
    let current = ImmutableState::decode(&current_bytes).unwrap();
    assert_eq!(
        current.tx_id, 30,
        "expected pinned historical dataset with 30 transactions"
    );
    let pin = smallaios_security::sha2::sha256(&current.signature.as_ref().unwrap().public_key);
    verify_signed_state(&current, &pin).unwrap();
    let mut states = String::from("tx_id\tbl_tx_id\talh\tanchor_response\n");
    for id in 1..=30 {
        let bytes = rpc(transport, headers, "VerifiableTxById", &tx_request(id, id));
        let name = format!("anchor_tx_{id:04}.pb");
        save(output, &mut manifest, &name, &bytes);
        let response = VerifiableTx::decode(&bytes).unwrap();
        let tx = response.tx.as_ref().unwrap();
        let header = tx.header.as_ref().unwrap();
        let alh = verify_tx(tx).expect("historical transaction hashes");
        let signed = ImmutableState {
            db: "defaultdb".into(),
            tx_id: id,
            tx_hash: alh.to_vec(),
            signature: response.signature,
        };
        verify_signed_state(&signed, &pin)
            .expect("historical envelope signature authenticates recomputed ALH");
        if id == 30 {
            assert_eq!(current.tx_hash, alh);
        }
        states.push_str(&format!(
            "{id}\t{}\t{}\t{name}\n",
            header.bl_tx_id,
            hex(&alh)
        ));
    }
    let pairs = [
        (12, 30),
        (15, 21),
        (20, 21),
        (12, 20),
        (10, 20),
        (15, 20),
        (1, 12),
        (10, 12),
        (12, 15),
        (20, 30),
        (21, 30),
        (30, 30),
        (11, 21),
        (19, 21),
        (11, 20),
        (1, 30),
    ];
    let mut nonempty = 0;
    let mut summary = String::from(
        "source\ttarget\tsource_bl\ttarget_bl\tadvance_terms\tadvance_inclusions\tresponse\n",
    );
    for (source, target) in pairs {
        let bytes = rpc(
            transport,
            headers,
            "VerifiableTxById",
            &tx_request(target, source),
        );
        let name = format!("advance_{source:04}_{target:04}.pb");
        save(output, &mut manifest, &name, &bytes);
        let response = VerifiableTx::decode(&bytes).unwrap();
        let proof = response.dual_proof.as_ref().unwrap();
        let terms = proof
            .linear_advance_proof
            .as_ref()
            .map_or(0, |proof| proof.linear_proof_terms.len());
        let inclusions = proof
            .linear_advance_proof
            .as_ref()
            .map_or(0, |proof| proof.inclusion_proofs.len());
        nonempty += usize::from(terms > 0);
        summary.push_str(&format!(
            "{source}\t{target}\t{}\t{}\t{terms}\t{inclusions}\t{name}\n",
            proof.source_tx_header.as_ref().unwrap().bl_tx_id,
            proof.target_tx_header.as_ref().unwrap().bl_tx_id
        ));
        eprintln!("captured advance {source}->{target}: {terms} terms, {inclusions} inclusions");
    }
    assert!(
        nonempty > 0,
        "historical dataset must produce a nonempty linear-advance proof"
    );
    std::fs::write(output.join("AUTHENTICATED_STATES.tsv"), states).unwrap();
    std::fs::write(output.join("PROOF_CASES.tsv"), summary).unwrap();
    capture_provenance(output, &manifest, &pin,
        "dataset source: test/data_long_linear_proof at pinned upstream commit, downloaded into temporary storage only\nfixture format: 47 unmodified live protobuf response bodies without gRPC prefix (1 CurrentState, 30 self-proven VerifiableTxById anchors, 16 proof-pair responses)\nanchor authenticity: every recomputed transaction ALH verified against its live response ECDSA signature and pinned signing key; tx30 also matched signed CurrentState\nall historical captures are read-only database RPCs; no upstream Go or historical database bytes are vendored\nproof pair coverage: source below target binary-link ID, source at/above target binary-link ID, long linear tails, identity proofs");
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    assert_eq!(args.len(), 5, "expected HOST PORT CA_PEM OUTPUT_DIRECTORY");
    let host = &args[1];
    let port = args[2].parse().expect("port");
    let output = PathBuf::from(&args[4]);
    std::fs::create_dir_all(&output).expect("create output directory");
    let mut trust =
        TrustStore::from_pem(&std::fs::read_to_string(&args[3]).expect("read CA")).expect("CA");
    if let Ok(encoded) = std::env::var("IMMUDB_FIXTURE_CA_PIN") {
        assert!(
            std::env::var_os("IMMUDB_FIXTURE_OPENSSL").is_none(),
            "CA pin option requires native TLS backend"
        );
        assert_eq!(encoded.len(), 64, "CA pin must contain 64 hex characters");
        let mut pin = [0; 32];
        for (destination, pair) in pin.iter_mut().zip(encoded.as_bytes().chunks_exact(2)) {
            let pair = std::str::from_utf8(pair).expect("ASCII CA pin");
            *destination = u8::from_str_radix(pair, 16).expect("hex CA pin");
        }
        trust.set_pin(pin);
    }
    let verifier = TrustStoreVerifier::new(
        &trust,
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64,
        true, // Developer-host wall clock; enforce certificate validity dates.
    );
    let stream = if let Ok(openssl) = std::env::var("IMMUDB_FIXTURE_OPENSSL") {
        let mut process = Command::new(openssl)
            .args([
                "s_client",
                "-quiet",
                "-tls1_3",
                "-alpn",
                "h2",
                "-verify_return_error",
                "-verify_hostname",
                host,
                "-servername",
                host,
                "-CAfile",
                &args[3],
                "-connect",
                &format!("{host}:{port}"),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("OpenSSL TLS oracle");
        LiveStream::OpenSsl {
            input: process.stdin.take().unwrap(),
            output: process.stdout.take().unwrap(),
            process,
        }
    } else {
        LiveStream::Native(
            TcpTlsStream::connect(
                host,
                port,
                ClientConfig {
                    require_alpn_h2: true,
                    server_name: Some(host),
                    require_pqc: false,
                },
                &verifier,
            )
            .expect("TLS handshake"),
        )
    };
    let mut transport = Recorder {
        inner: transport::TlsGrpcTransport::new(stream, format!("{host}:{port}")),
        last_body: Vec::new(),
        last_set_request: Vec::new(),
    };
    let mut headers = vec![
        Header::new("content-type", "application/grpc"),
        Header::new("te", "trailers"),
    ];
    let mut login = Vec::new();
    field(1, b"immudb", &mut login);
    field(2, b"immudb", &mut login);
    let login_body = rpc(&mut transport, &headers, "Login", &login);
    let body = &login_body;
    let mut cursor = 0;
    assert_eq!(decode_key(body, &mut cursor).unwrap(), (1, WireType::Len));
    let token = std::str::from_utf8(decode_len_delim(body, &mut cursor, 8192).unwrap())
        .unwrap()
        .to_owned();
    headers.push(Header::new("authorization", format!("Bearer {token}")));
    match std::env::var("IMMUDB_FIXTURE_MODE").as_deref() {
        Ok("codec") => {
            capture_codec(&mut transport, &token, &output);
            return;
        }
        Ok("advance") => {
            capture_advance(&mut transport, &headers, &output);
            return;
        }
        Ok("proof") | Err(_) => {}
        Ok(other) => panic!("unknown fixture mode: {other}"),
    }
    let mut store = MemoryStore;
    let widths = [
        1usize, 2, 3, 4, 5, 7, 8, 9, 15, 16, 17, 31, 32, 33, 63, 64, 65, 127, 128, 129, 255, 256,
        257, 511, 512, 513, 1023, 1024,
    ];
    let initial = ImmudbClient::new(
        &mut transport,
        &mut store,
        token.clone(),
        "defaultdb".into(),
    )
    .current_state()
    .unwrap();
    assert_eq!(
        initial.tx_id, 0,
        "fixture generator requires a new empty defaultdb"
    );
    let mut manifest = String::new();
    let mut previous = 0;
    let mut signing_pin = String::new();
    for width in widths {
        let kvs: Vec<_> = (0..width)
            .map(|index| KeyValue {
                key: format!("w{width:04}-{index:04}").into_bytes(),
                value: format!("v{index:04}").into_bytes(),
                metadata: None,
            })
            .collect();
        let chosen_key = kvs[width - 1].key.clone();
        let verified = ImmudbClient::new(
            &mut transport,
            &mut store,
            token.clone(),
            "defaultdb".into(),
        )
        .verifiable_set(kvs, previous)
        .expect("live VerifiableSet");
        save(
            &output,
            &mut manifest,
            &format!("tx_w{width:04}.pb"),
            &transport.last_body[5..],
        );
        let tx = verified.tx.as_ref().expect("transaction");
        let alh = verify_tx(tx).expect("live transaction hash verification");
        previous = tx.header.as_ref().unwrap().id;
        let state = ImmudbClient::new(
            &mut transport,
            &mut store,
            token.clone(),
            "defaultdb".into(),
        )
        .current_state()
        .expect("live CurrentState");
        let state_body = &transport.last_body[5..];
        save(
            &output,
            &mut manifest,
            &format!("state_v1_w{width:04}.bin"),
            state_body,
        );
        if width <= 5 {
            let mut tampered = state_body.to_vec();
            tampered[bytes_range(state_body, 3).start] ^= 1;
            save(
                &output,
                &mut manifest,
                &format!("state_v1_w{width:04}_tampered_hash.bin"),
                &tampered,
            );
            let mut tampered = state_body.to_vec();
            let signature = bytes_range(state_body, 4);
            let signature_bytes = bytes_range(&state_body[signature.clone()], 2);
            tampered[signature.start + signature_bytes.end - 1] ^= 1;
            save(
                &output,
                &mut manifest,
                &format!("state_v1_w{width:04}_tampered_signature.bin"),
                &tampered,
            );
        }
        assert_eq!(state.tx_id, previous);
        assert_eq!(state.tx_hash, alh);
        let pin = smallaios_security::sha2::sha256(
            &state
                .signature
                .as_ref()
                .expect("server signing must be enabled")
                .public_key,
        );
        verify_signed_state(&state, &pin).expect("live signed state");
        signing_pin = hex(&pin);
        let mut key_request = Vec::new();
        field(1, &chosen_key, &mut key_request);
        let mut request = Vec::new();
        field(1, &key_request, &mut request);
        let bytes = rpc(&mut transport, &headers, "VerifiableGet", &request);
        save(
            &output,
            &mut manifest,
            &format!("inclusion_v1_w{width:04}.bin"),
            &bytes,
        );
        eprintln!("captured width={width} tx={previous}");
    }
    for source in 1..=12 {
        let mut key_request = Vec::new();
        field(1, b"w1024-1023", &mut key_request);
        let mut request = Vec::new();
        field(1, &key_request, &mut request);
        encode_key(2, WireType::Varint, &mut request);
        encode_varint(source, &mut request);
        let bytes = rpc(&mut transport, &headers, "VerifiableGet", &request);
        save(
            &output,
            &mut manifest,
            &format!("dual_v1_{source:04}_{previous:04}.bin"),
            &bytes,
        );
    }
    std::fs::write(output.join("SHA256SUMS"), manifest).unwrap();
    let backend = if std::env::var_os("IMMUDB_FIXTURE_OPENSSL").is_some() {
        "OpenSSL TLS 1.3 oracle (verified CA + hostname, ALPN h2); SmallAIOS Rust HTTP/2 + protobuf"
    } else {
        "SmallAIOS Rust TLS 1.3 + HTTP/2 + protobuf"
    };
    std::fs::write(output.join("PROVENANCE.txt"), format!("immudb release: v1.11.0\nupstream commit: f07d3ac01c068e3d6e760afaaf1f1db20b36d0bc\nimage: codenotary/immudb:1.11.0\nimage digest: sha256:460cb34bb0a690ee743336a174c59f2f24edf79dd00c26d936717495db32d1cf\ntransport: {backend}\nstate-signing key SHA-256 (uncompressed SEC1): {signing_pin}\ndatabase: defaultdb\nfixture format: 96 raw unmodified protobuf response bodies, without gRPC prefix; 10 explicitly named derived tampered signed states\ncounts: 28 transaction bodies, 28 inclusion proofs (width 1..1024), 12 wide-gap dual proofs, 28 signed states, 10 derived tampered signed states\ntampered_hash derivation: XOR 1 into the first byte of ImmutableState.txHash (field 3), leaving the captured signature unchanged\ntampered_signature derivation: XOR 1 into the last byte of ImmutableState.signature.signature (field 4, nested field 2)\nderived mutation expected result: VerifyError::BadSignature\n")).unwrap();
}
