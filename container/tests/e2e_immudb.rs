// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Production exporter lifecycle against an explicitly provisioned local fixture.
//!
//! Run the ignored test with the pinned immudb v1.11.0 sidecar running:
//! `cargo test -p smallaios-container --features audit-export --test e2e_immudb
//! production_lifecycle_exports_and_resumes -- --ignored --exact --nocapture`.
//! `container/tests/scripts/run_immudb_lifecycle.sh` provisions a disposable
//! owned fixture and runs that test, the two entry-limit tests
//! (`production_batches_respect_server_entry_limit`,
//! `immudb_default_entry_limit_controls`),
//! `http_service_records_reach_immudb_across_restart`, which drives the real
//! Linux service binary in a second container instead of the included modules,
//! and `production_export_survives_server_restart`, which stops and starts
//! that owned immudb container and then replaces the exporter's token file.
//! Test-only inputs: SMALLAIOS_AUDIT_E2E_PORT (numeric loopback port),
//! SMALLAIOS_AUDIT_E2E_CA_PEM (public CA), SMALLAIOS_AUDIT_E2E_TLS_PIN
//! (CA DER SHA-256), SMALLAIOS_AUDIT_E2E_STATE_PIN (uncompressed signing-key
//! SEC1 SHA-256). Supply independently retained pins, never peer-derived pins.
//! The fixture uses default immudb login credentials and defaultdb (each
//! entry-limit test creates its own new, empty database instead); never point
//! this harness at production data. No credential or Login body is printed.
//!
//! Only the data directory is injected. Management, Ring, tap, queue, worker,
//! VerifiedWriter, native TLS, local audit and state persistence are unchanged
//! production implementations. Session events use an actual validated test
//! session identity. This does not exercise interactive password entry or
//! claim network telemetry publication. The included modules bring their unit
//! tests into this target: count this named E2E once, not those duplicates.

#![cfg(all(feature = "audit-export", unix))]

#[path = "../src/audit_export_runtime/mod.rs"]
#[allow(dead_code)]
mod audit_export_runtime;
#[path = "../src/management_console/mod.rs"]
#[allow(dead_code)]
mod management_console;

use audit_export_runtime::transport::{connect_immudb, TlsGrpcTransport};
use management_console::{authenticated_test_identity, CommandHandler, SessionEvent};
use smallaios_audit_export::config::Config;
use smallaios_audit_export::immudb::client::{
    ClientError, GrpcStatus, ImmudbClient, RetryClass, VerificationStage,
};
use smallaios_audit_export::immudb::schema::{ImmutableState, KeyValue};
use smallaios_audit_export::immudb::state::{PersistedState, StateStore, StateStoreError};
use smallaios_audit_export::immudb::transport::{GrpcTransport, Header};
use smallaios_audit_export::immudb::verified_write::{verify_saved_anchor, VerifiedWriter};
use smallaios_audit_export::immudb::verify::{
    merkle_branch, merkle_leaf, verify_signed_state, verify_tx, VerifyError,
};
use smallaios_audit_export::immudb::wire::{
    decode_key, decode_len_delim, decode_varint, encode_key, encode_len_delim, WireType,
};
use smallaios_audit_export::immudb::MAX_TX_ENTRIES_PER_REQUEST;
use smallaios_auth::{ConsoleSink, Role};
use smallaios_mgmt::audit::{
    fingerprint_hex, serialize_for_hash, AuditAction, AuditRecord, AuditSurface, JsonValue,
};
use smallaios_mgmt::host_identity::HostId;
use smallaios_mgmt::surface_zenoh::json::{self, JsonValue as Json};
use smallaios_security::crypto::sha3::sha3_256;
use smallaios_security::sha2::sha256;
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const WAIT_LIMIT: Duration = Duration::from_secs(30);
const DISPOSABLE_IMAGE: &str =
    "codenotary/immudb@sha256:460cb34bb0a690ee743336a174c59f2f24edf79dd00c26d936717495db32d1cf";

/// Only the new fixture made by run_immudb_tamper.sh is eligible for mutation.
/// No existing soak database, arbitrary Docker name, or production path is used.
struct DisposableFixture {
    root: PathBuf,
    name: String,
}

impl DisposableFixture {
    fn from_runner() -> Self {
        let root = PathBuf::from(input("SMALLAIOS_AUDIT_TAMPER_ROOT"));
        assert_eq!(root.canonicalize().unwrap(), root);
        assert!(root
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("smallaios-audit-tamper."));
        let id =
            fs::read_to_string(root.join("owned.marker")).expect("new fixture ownership marker");
        assert!(
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        );
        let name = input("SMALLAIOS_AUDIT_TAMPER_CONTAINER");
        assert_eq!(name, format!("smallaios-audit-tamper-{id}"));
        let fixture = Self { root, name };
        assert_eq!(
            fixture.inspect("{{index .Config.Labels \"smallaios.disposable-tamper\"}}"),
            id
        );
        assert_eq!(fixture.inspect("{{.Config.Image}}"), DISPOSABLE_IMAGE);
        assert_eq!(
            fixture.inspect(
                "{{range .Mounts}}{{if eq .Destination \"/native\"}}{{.Source}}{{end}}{{end}}"
            ),
            fixture.root.join("server").display().to_string()
        );
        assert_eq!(fixture.inspect("{{.State.Running}}"), "true");
        fixture
    }

    fn docker(&self, arguments: &[&str]) -> String {
        docker(arguments, &self.name)
    }

    fn inspect(&self, format: &str) -> String {
        self.docker(&["inspect", "--format", format])
    }

    fn port(&self) -> u16 {
        let port =
            self.inspect("{{(index (index .NetworkSettings.Ports \"3322/tcp\") 0).HostPort}}");
        assert_eq!(
            self.inspect("{{(index (index .NetworkSettings.Ports \"3322/tcp\") 0).HostIp}}"),
            "127.0.0.1"
        );
        let port = port.parse().expect("numeric owned loopback port");
        assert_ne!(port, 0);
        port
    }

    fn stop(&self) {
        self.docker(&["stop", "--time", "10"]);
        assert_eq!(self.inspect("{{.State.Running}}"), "false");
    }
}

/// One Docker command on one owned container.
fn docker(arguments: &[&str], name: &str) -> String {
    let output = Command::new("docker")
        .args(arguments)
        .arg(name)
        .output()
        .expect("owned fixture Docker control");
    assert!(
        output.status.success(),
        "owned fixture Docker command failed; details withheld"
    );
    String::from_utf8(output.stdout)
        .expect("Docker control UTF-8")
        .trim()
        .to_owned()
}

/// Pinned singleapp framing is a four-byte BE metadata length, metadata, then
/// raw tree digests. Require the entire tiny three-leaf tree to match known
/// authenticated ALHs before selecting its first digest. No upstream code is
/// copied: this independently constructs leaf1, leaf2, root12, leaf3, root123.
fn disposable_tree_offset(bytes: &[u8], alhs: &[[u8; 32]; 3]) -> Option<usize> {
    let metadata = u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
    if metadata == 0 || metadata > 64 * 1024 {
        return None;
    }
    let offset = 4usize.checked_add(metadata)?;
    let leaves = alhs.map(|alh| merkle_leaf(&alh));
    let root12 = merkle_branch(&leaves[0], &leaves[1]);
    let expected = [
        leaves[0],
        leaves[1],
        root12,
        leaves[2],
        merkle_branch(&root12, &leaves[2]),
    ];
    (bytes.get(offset..)? == expected.concat()).then_some(offset)
}

fn mutate_owned_first_tree_leaf(fixture: &DisposableFixture, alhs: &[[u8; 32]; 3]) -> [u8; 32] {
    assert_eq!(
        fixture.inspect("{{.State.Running}}"),
        "false",
        "stop before mutation"
    );
    let mut path = fixture.root.clone();
    for component in ["server", "data", "defaultdb", "aht", "tree"] {
        path.push(component);
        assert!(
            fs::symlink_metadata(&path).unwrap().is_dir(),
            "owned tree ancestry must not be symlinks"
        );
    }
    path.push("00000000.sha");
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
        .expect("open exact stopped fixture tree without following links");
    let metadata = file.metadata().unwrap();
    assert!(metadata.is_file());
    assert_eq!(metadata.nlink(), 1);
    assert_eq!(metadata.uid(), fs::metadata(&fixture.root).unwrap().uid());
    assert!(
        metadata.len() <= 64 * 1024 + 164,
        "only the tiny new fixture tree is eligible"
    );
    let mut before = Vec::new();
    (&mut file)
        .take(64 * 1024 + 165)
        .read_to_end(&mut before)
        .unwrap();
    let offset =
        disposable_tree_offset(&before, alhs).expect("exact authenticated three-leaf tree bytes");
    private_write(&fixture.root.join("aht-tree.before.bin"), &before);
    fs::File::open(&fixture.root).unwrap().sync_all().unwrap();
    let mut changed_leaf = merkle_leaf(&alhs[0]);
    changed_leaf[0] ^= 1;
    file.seek(SeekFrom::Start(offset as u64)).unwrap();
    file.write_all(&changed_leaf[..1]).unwrap(); // Exactly one bit in one digest.
    file.sync_all().unwrap();
    file.seek(SeekFrom::Start(0)).unwrap();
    let mut after = Vec::new();
    file.read_to_end(&mut after).unwrap();
    let mut expected = before.clone();
    expected[offset] ^= 1;
    assert_eq!(after, expected, "no other stored byte changed");
    assert_eq!(
        fs::read(fixture.root.join("aht-tree.before.bin")).unwrap(),
        before
    );
    changed_leaf
}

#[test]
fn disposable_tree_selector_rejects_wrong_layout_or_untrusted_nodes() {
    let alhs = [[1; 32], [2; 32], [3; 32]];
    let leaves = alhs.map(|alh| merkle_leaf(&alh));
    let root12 = merkle_branch(&leaves[0], &leaves[1]);
    let mut bytes = vec![0, 0, 0, 1, 7];
    bytes.extend_from_slice(
        &[
            leaves[0],
            leaves[1],
            root12,
            leaves[2],
            merkle_branch(&root12, &leaves[2]),
        ]
        .concat(),
    );
    assert_eq!(disposable_tree_offset(&bytes, &alhs), Some(5));
    for index in 0..bytes.len() {
        let mut changed = bytes.clone();
        changed[index] ^= 1;
        if index != 4 {
            assert_eq!(disposable_tree_offset(&changed, &alhs), None);
        }
    }
    for end in 0..bytes.len() {
        assert_eq!(disposable_tree_offset(&bytes[..end], &alhs), None);
    }
    bytes.push(0);
    assert_eq!(disposable_tree_offset(&bytes, &alhs), None);
}

/// ClientError may contain an untrusted gRPC message. Never format it in
/// fixture assertions: even an error response must not echo credentials.
trait ClientResultExt<T> {
    fn expect_sanitized(self, context: &'static str) -> T;
}

impl<T> ClientResultExt<T> for Result<T, ClientError> {
    fn expect_sanitized(self, context: &'static str) -> T {
        self.unwrap_or_else(|_| panic!("{context}; client details withheld"))
    }
}

#[test]
fn client_assertions_do_not_echo_server_error_messages() {
    let response: Result<(), ClientError> = Err(ClientError::Grpc {
        status: 16,
        class: smallaios_audit_export::immudb::client::RetryClass::HaltWithAudit,
        message: Some("never-echo-the-bearer-token".into()),
    });
    let panic = std::panic::catch_unwind(|| response.expect_sanitized("fixture call failed"))
        .expect_err("client failure must fail the test");
    let text = panic.downcast_ref::<String>().unwrap();
    assert_eq!(text, "fixture call failed; client details withheld");
}

fn input(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("missing explicit test fixture input {name}"))
}

fn digest(hex: &str) -> [u8; 32] {
    assert_eq!(hex.len(), 64, "expected SHA-256 hex length");
    let mut out = [0; 32];
    for (byte, pair) in out.iter_mut().zip(hex.as_bytes().chunks_exact(2)) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).expect("ASCII hex"), 16)
            .expect("SHA-256 hex");
    }
    out
}

fn private_write(path: &Path, body: &[u8]) {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .expect("exclusive private test file");
    file.write_all(body).expect("write private test file");
    file.sync_all().expect("sync private test file");
}

/// Read-only oracle: the production worker is the only writer under test.
struct NoWrites;
impl StateStore for NoWrites {
    fn load(&self) -> Result<Option<PersistedState>, StateStoreError> {
        Ok(None)
    }
    fn save(&mut self, _: &PersistedState) -> Result<(), StateStoreError> {
        panic!("the read-only oracle must not persist state")
    }
}

fn fixture_login(transport: &mut impl GrpcTransport) -> String {
    let mut request = Vec::new();
    for tag in [1, 2] {
        encode_key(tag, WireType::Len, &mut request);
        encode_len_delim(b"immudb", &mut request);
    }
    let mut frame = vec![0];
    frame.extend_from_slice(&(request.len() as u32).to_be_bytes());
    frame.extend_from_slice(&request);
    let response = transport
        .unary_call(
            "/immudb.schema.ImmuService/Login",
            &[
                Header::new("content-type", "application/grpc"),
                Header::new("te", "trailers"),
            ],
            &frame,
        )
        .expect("native TLS fixture Login transport");
    assert_eq!(response.grpc_status(), 0, "fixture Login status");
    assert!(response.body.len() >= 5, "Login gRPC prefix");
    assert_eq!(response.body[0], 0, "uncompressed Login response");
    let length = u32::from_be_bytes(response.body[1..5].try_into().unwrap()) as usize;
    assert_eq!(response.body.len() - 5, length, "exact Login frame length");
    let body = &response.body[5..];
    let mut cursor = 0;
    assert_eq!(decode_key(body, &mut cursor).unwrap(), (1, WireType::Len));
    let bytes = decode_len_delim(body, &mut cursor, 8192).expect("bounded Login token");
    let token = std::str::from_utf8(bytes).expect("token UTF-8").to_owned();
    assert!(!token.is_empty(), "fixture returned an empty token");
    token
}

#[derive(Default)]
struct Output(Vec<u8>);
impl ConsoleSink for Output {
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        self.0.extend_from_slice(bytes);
        Ok(())
    }
}

fn status(runtime: &mut impl CommandHandler) -> String {
    let viewer = authenticated_test_identity("e2e-observer", Role::Viewer);
    let mut output = Output::default();
    runtime
        .handle(&viewer, "audit-export status", &mut output)
        .expect("real status command");
    String::from_utf8(output.0).expect("status UTF-8")
}

fn wait_status(runtime: &mut impl CommandHandler, predicate: impl Fn(&str) -> bool) {
    let started = Instant::now();
    loop {
        let current = status(runtime);
        assert!(
            !current.contains("HALT"),
            "sanitized exporter status: {current}"
        );
        if predicate(&current) {
            return;
        }
        assert!(
            started.elapsed() < WAIT_LIMIT,
            "exporter deadline; sanitized status: {current}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn emit_login(runtime: &mut impl CommandHandler, username: &str) {
    let identity = authenticated_test_identity(username, Role::Viewer);
    runtime
        .session_event(SessionEvent {
            action: "auth_login",
            username: identity.username(),
            role: identity.role(),
            session_id: identity.session_id(),
        })
        .expect("real session event enters Ring");
}

fn saved(config: &Config, signing_pin: &[u8; 32]) -> PersistedState {
    let bytes = fs::read(&config.state_path).expect("production worker saved state");
    let state = PersistedState::decode(&bytes).expect("saved state codec");
    verify_saved_anchor(Some(&state), &config.database, signing_pin)
        .expect_sanitized("independently authenticated saved state");
    assert_eq!(
        fs::metadata(&config.state_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    state
}

fn host_id(data: &Path) -> HostId {
    let text = fs::read_to_string(data.join("system.toml")).expect("persistent system.toml");
    let table = smallaios_mgmt::toml::parse(&text).expect("system TOML");
    smallaios_mgmt::loader_toml::system_host_id(&table)
        .expect("typed host ID")
        .expect("host ID initialized before export")
}

fn records(data: &Path) -> Vec<(String, Json)> {
    let text = fs::read_to_string(data.join("audit/log.jsonl")).expect("durable local audit");
    assert!(
        text.is_empty() || text.ends_with('\n'),
        "all local records complete"
    );
    text.lines()
        .map(|line| {
            (
                line.to_owned(),
                json::decode(line.as_bytes()).expect("audit JSON"),
            )
        })
        .collect()
}

fn action(record: &Json) -> &str {
    record
        .get("action")
        .and_then(Json::as_str)
        .expect("audit action")
}

/// Reconstruct only the known login emitted by this test. The production
/// restart itself verifies the entire on-disk chain, including typed extras.
fn expected_entry(data: &Path, host: HostId, username: &str) -> (u64, Vec<u8>, Vec<u8>) {
    let all = records(data);
    let found: Vec<_> = all
        .iter()
        .enumerate()
        .filter(|(_, (_, record))| {
            action(record) == "auth_login"
                && record
                    .get("who")
                    .and_then(Json::as_str)
                    .is_some_and(|who| who.contains(&format!(":{username}@tty/session:")))
        })
        .collect();
    assert_eq!(found.len(), 1, "one committed login for this generation");
    let (index, (line, object)) = found[0];
    let ordinal = (index + 1) as u64;
    let (key, value) = expected_login(ordinal, host, line, object);
    (ordinal, key, value)
}

fn expected_login(ordinal: u64, host: HostId, line: &str, object: &Json) -> (Vec<u8>, Vec<u8>) {
    assert_eq!(object.get("code").and_then(Json::as_int), Some(0));
    expected_record(ordinal, host, line, object, AuditAction::AuthLogin)
}

/// Rebuild the record from its parsed fields, require the exact local line and
/// hash, and derive the key and wrapped value the exporter must have sent.
fn expected_record(
    ordinal: u64,
    host: HostId,
    line: &str,
    object: &Json,
    action: AuditAction,
) -> (Vec<u8>, Vec<u8>) {
    let record = AuditRecord {
        ts_ns: object.get("ts").and_then(Json::as_u64).unwrap(),
        who: object.get("who").and_then(Json::as_str).unwrap().into(),
        surface: AuditSurface::from_name(object.get("surface").and_then(Json::as_str).unwrap())
            .unwrap(),
        action,
        before: JsonValue::Null,
        after: JsonValue::Null,
        code: i32::try_from(object.get("code").and_then(Json::as_int).unwrap()).unwrap(),
        prev_hash: digest(object.get("prev_hash").and_then(Json::as_str).unwrap()),
        hash: digest(object.get("hash").and_then(Json::as_str).unwrap()),
        signature: Vec::new(),
    };
    assert_eq!(record.to_jsonl(), line, "exact canonical record bytes");
    let canonical = serialize_for_hash(&record);
    assert_eq!(sha3_256(&canonical).as_bytes(), &record.hash);
    let key = format!("audit/{host}/{:020}/{ordinal:016x}", record.ts_ns).into_bytes();
    let value = format!(
        "{{\"record\":{line},\"local_sha3\":\"{}\",\"remote_sha256\":\"{}\"}}",
        fingerprint_hex(&record.hash),
        fingerprint_hex(&sha256(&canonical)),
    )
    .into_bytes();
    (key, value)
}

/// Read every transaction back while the exporter drains, and require each
/// `expected` record once by key, in FIFO order, with its exact value. Returns
/// the final saved state, its recomputed hash and the number of entries.
fn read_back_fifo(
    transport: &mut impl GrpcTransport,
    token: &str,
    config: &Config,
    signing_pin: &[u8; 32],
    expected: &BTreeMap<Vec<u8>, (usize, Vec<u8>)>,
    runtime: &mut impl CommandHandler,
) -> (PersistedState, Vec<u8>, usize) {
    let mut store = NoWrites;
    let mut oracle =
        ImmudbClient::new(transport, &mut store, token.into(), config.database.clone());
    let mut next = 0; // FIFO position after the newest record seen so far
    let mut entries = 0;
    let mut previous_alh: Option<Vec<u8>> = None;
    let mut tx_id = 0;
    let drain_started = Instant::now();
    let last = loop {
        let head = saved(config, signing_pin);
        while tx_id < head.tx_id {
            tx_id += 1;
            let response = oracle
                .verifiable_tx_by_id(tx_id, tx_id)
                .expect_sanitized("read back every transaction");
            let tx = response.tx.as_ref().unwrap();
            let alh = verify_tx(tx).expect("transaction Eh and ALH");
            verify_signed_state(
                &ImmutableState {
                    db: config.database.clone(),
                    tx_id,
                    tx_hash: alh.to_vec(),
                    signature: response.signature,
                },
                signing_pin,
            )
            .expect("independent signature for every transaction");
            if let Some(previous) = previous_alh.replace(alh.to_vec()) {
                assert_eq!(tx.header.as_ref().unwrap().prev_alh, previous);
            }
            // Each transaction is one gap-free FIFO run. Only a retry whose
            // first attempt had committed may repeat positions, and then with
            // the same keys and values, so no key gets a second meaning.
            let mut positions = Vec::new();
            for entry in &tx.entries {
                let (position, value) = expected
                    .get(entry.key.strip_prefix(&[0]).expect("plain key domain"))
                    .expect("only this test's records");
                let mut encoded = vec![0]; // pinned database plain-value domain
                encoded.extend_from_slice(value);
                assert_eq!(entry.h_value, sha256(&encoded));
                positions.push(*position);
            }
            positions.sort_unstable();
            assert!(positions.windows(2).all(|pair| pair[1] == pair[0] + 1));
            assert!(positions[0] <= next, "no record was skipped");
            next = next.max(positions.last().unwrap() + 1);
            entries += positions.len();
        }
        if next == expected.len() {
            break head;
        }
        let current = status(runtime);
        assert!(!current.contains("HALT"), "sanitized status: {current}");
        assert!(
            drain_started.elapsed() < WAIT_LIMIT,
            "pending records did not drain; sanitized status: {current}"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    (
        last,
        previous_alh.expect("at least one transaction"),
        entries,
    )
}

fn verify_server_entries<T: GrpcTransport>(
    client: &mut ImmudbClient<'_, T, NoWrites>,
    saved: &PersistedState,
    signing_pin: &[u8; 32],
    entries: &[(&[u8], &[u8])],
) {
    let response = client
        .verifiable_tx_by_id(saved.tx_id, saved.tx_id)
        .expect_sanitized("read back production worker transaction");
    let tx = response.tx.as_ref().expect("transaction body");
    let alh = verify_tx(tx).expect("recompute read-back transaction root and ALH");
    assert_eq!(alh.as_slice(), saved.tx_hash);
    verify_signed_state(
        &ImmutableState {
            db: saved.db.clone(),
            tx_id: saved.tx_id,
            tx_hash: alh.to_vec(),
            signature: response.signature,
        },
        signing_pin,
    )
    .expect("read-back signed transaction");
    client
        .verify_consistency(
            response.dual_proof.as_ref().unwrap(),
            saved.tx_id,
            saved.tx_id,
            &alh,
            &alh,
        )
        .expect_sanitized("read-back identity proof");
    assert_eq!(
        tx.entries.len(),
        entries.len(),
        "only the configured batch, excluding self-events"
    );
    for (key, value) in entries {
        let mut encoded_key = vec![0]; // pinned database plain-key domain
        encoded_key.extend_from_slice(key);
        let mut encoded_value = vec![0]; // pinned database plain-value domain
        encoded_value.extend_from_slice(value);
        let matching: Vec<_> = tx
            .entries
            .iter()
            .filter(|entry| entry.key == encoded_key)
            .collect();
        assert_eq!(matching.len(), 1, "one stable host/timestamp/ordinal key");
        assert_eq!(matching[0].h_value, sha256(&encoded_value));
        assert_eq!(matching[0].v_len as usize, encoded_value.len());
    }
}

fn root_config(runtime: &mut impl CommandHandler, setting: &str) {
    let identity = authenticated_test_identity("e2e-root", Role::Root);
    let mut output = Output::default();
    runtime
        .handle(
            &identity,
            &format!("audit-export config {setting}"),
            &mut output,
        )
        .expect("actual authenticated Root configuration command");
    assert_eq!(output.0, b"configuration committed\n");
}

fn successful_tx(status: &str) -> Option<u64> {
    status.split_once("success tx=")?.1.trim().parse().ok()
}

fn assert_self_events(data: &Path, state: &PersistedState, expected_successes: usize) {
    let all = records(data);
    let successes = all
        .iter()
        .filter(|(_, record)| {
            action(record) == "audit_export_attempt"
                && record.get("code").and_then(Json::as_int) == Some(0)
        })
        .count();
    assert_eq!(successes, expected_successes);
    let state_events: Vec<_> = all
        .iter()
        .filter(|(_, record)| action(record) == "immudb_state")
        .collect();
    assert_eq!(state_events.len(), expected_successes);
    let extra = state_events.last().unwrap().1.get("extra").unwrap();
    assert_eq!(extra.get("tx_id").and_then(Json::as_u64), Some(state.tx_id));
    assert_eq!(
        extra.get("db").and_then(Json::as_str),
        Some(state.db.as_str())
    );
    let mut signature_hex = String::with_capacity(state.signature.len() * 2);
    for byte in &state.signature {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        signature_hex.push(char::from(HEX[(byte >> 4) as usize]));
        signature_hex.push(char::from(HEX[(byte & 15) as usize]));
    }
    assert_eq!(
        extra.get("signature_hex").and_then(Json::as_str),
        Some(signature_hex.as_str())
    );
    assert_eq!(
        extra.get("tx_hash_hex").and_then(Json::as_str),
        Some(fingerprint_hex(state.tx_hash.as_slice().try_into().unwrap()).as_str())
    );
    assert!(extra.get("observed_ts_ns").and_then(Json::as_u64).unwrap() > 0);
    assert!(all.iter().all(|(_, record)| ![
        "audit_export_proof_failure",
        "audit_export_rollback_suspected",
        "audit_export_decode_failure"
    ]
    .contains(&action(record))));
    for pair in all.windows(2) {
        assert_eq!(pair[1].1.get("prev_hash"), pair[0].1.get("hash"));
    }
}

#[test]
#[ignore = "requires explicitly provisioned pinned local immudb TLS fixture"]
fn production_lifecycle_exports_and_resumes() {
    let port = input("SMALLAIOS_AUDIT_E2E_PORT")
        .parse::<u16>()
        .expect("numeric loopback port");
    assert_ne!(port, 0);
    // Host is intentionally not configurable: no accidental production egress.
    let endpoint = format!("https://localhost:{port}");
    let ca = fs::read(input("SMALLAIOS_AUDIT_E2E_CA_PEM")).expect("public fixture CA");
    let tls_pin = input("SMALLAIOS_AUDIT_E2E_TLS_PIN");
    let state_pin = input("SMALLAIOS_AUDIT_E2E_STATE_PIN");
    let _ = digest(&tls_pin);
    let signing_pin = digest(&state_pin);
    let data = tempfile::TempDir::new().expect("isolated production data root");
    audit_export_runtime::ensure_directory(data.path()).unwrap();
    let exporter = data.path().join("audit_export");
    audit_export_runtime::ensure_directory(&exporter).unwrap();
    let trust = exporter.join("ca.pem");
    private_write(&trust, &ca);
    let config = Config {
        enabled: true,
        endpoint,
        database: "defaultdb".into(),
        token_path: exporter.join("immudb.token").display().to_string(),
        state_path: exporter.join("last_state.bin").display().to_string(),
        trust_store_path: trust.display().to_string(),
        server_pubkey_fingerprint: tls_pin,
        state_signing_pubkey_fingerprint: state_pin,
        batch_size: 1,
        batch_interval_ms: 100,
        backoff_initial_ms: 100,
        backoff_cap_ms: 1000,
        buffer_bytes: 1024 * 1024,
        include_actions: vec!["auth_login".into()],
        ..Config::default()
    };
    config.validate().expect("valid real exporter config");
    let stream = connect_immudb(&config).expect("pinned native TLS1.3 h2 fixture");
    let mut transport = TlsGrpcTransport::new(stream, format!("localhost:{port}"));
    let token = fixture_login(&mut transport);
    private_write(Path::new(&config.token_path), token.as_bytes());
    private_write(
        &exporter.join("immudb.toml"),
        config.to_toml_string().as_bytes(),
    );
    let mut oracle_store = NoWrites;
    let mut oracle = ImmudbClient::new(
        &mut transport,
        &mut oracle_store,
        token.clone(),
        "defaultdb".into(),
    );
    let initial = oracle
        .current_state()
        .expect_sanitized("fixture initial CurrentState");
    verify_signed_state(&initial, &signing_pin).expect("independent signing pin");

    let mut runtime = audit_export_runtime::start_configured_at(data.path())
        .unwrap_or_else(|error| {
            for (_, record) in records(data.path()) {
                eprintln!(
                    "startup diagnostic action={} code={:?} extra={:?}",
                    action(&record),
                    record.get("code"),
                    record.get("extra")
                );
            }
            panic!("local production startup rejected: {error}");
        })
        .unwrap();
    wait_status(&mut runtime, |s| {
        s.contains("last_result=ready") || s.contains("last_result=running")
    });
    assert!(
        !Path::new(&config.state_path).exists(),
        "bootstrap must not save unrelated CurrentState"
    );
    let host = host_id(data.path());
    emit_login(&mut runtime, "e2e-first");
    wait_status(&mut runtime, |s| s.contains("success tx="));
    let first = saved(&config, &signing_pin);
    assert!(first.tx_id > initial.tx_id);
    assert_self_events(data.path(), &first, 1);
    let (first_ordinal, first_key, first_value) = expected_entry(data.path(), host, "e2e-first");
    verify_server_entries(
        &mut oracle,
        &first,
        &signing_pin,
        &[(&first_key, &first_value)],
    );

    // Exercise real Root ConfigSurface -> durable config/audit -> live worker
    // updates without replacing this Management or its exporter generation.
    root_config(&mut runtime, "exporter.batch_size 2");
    root_config(&mut runtime, "exporter.batch_interval_ms 60000");
    // The production update channel has capacity one. This third acknowledged
    // send requires consumption of the interval update before event injection;
    // the consumer applies updates before polling, so no short sleep or
    // sub-100ms scheduling assumption is needed to obtain a two-record batch.
    root_config(&mut runtime, "exporter.backoff_initial_ms 200");
    let reloaded_config =
        audit_export_runtime::load_config(&fs::read(exporter.join("immudb.toml")).unwrap())
            .unwrap();
    assert_eq!(reloaded_config.batch_size, 2);
    assert_eq!(reloaded_config.batch_interval_ms, 60000);
    assert_eq!(host_id(data.path()), host);
    emit_login(&mut runtime, "e2e-live-a");
    emit_login(&mut runtime, "e2e-live-b");
    wait_status(&mut runtime, |s| {
        successful_tx(s).is_some_and(|id| id > first.tx_id)
    });
    let reloaded = saved(&config, &signing_pin);
    assert!(reloaded.tx_id > first.tx_id);
    assert_self_events(data.path(), &reloaded, 2);
    let (_, live_key_a, live_value_a) = expected_entry(data.path(), host, "e2e-live-a");
    let (_, live_key_b, live_value_b) = expected_entry(data.path(), host, "e2e-live-b");
    verify_server_entries(
        &mut oracle,
        &reloaded,
        &signing_pin,
        &[(&live_key_a, &live_value_a), (&live_key_b, &live_value_b)],
    );
    drop(runtime); // joins the actual sole writer and releases namespace locks
    let previous_count = records(data.path()).len() as u64;
    let state_bytes = fs::read(&config.state_path).unwrap();

    let mut runtime = audit_export_runtime::start_configured_at(data.path())
        .unwrap()
        .unwrap();
    wait_status(&mut runtime, |s| {
        s.contains("last_result=ready") || s.contains("last_result=running")
    });
    assert_eq!(
        host_id(data.path()),
        host,
        "restart must not reroll host identity"
    );
    assert_eq!(
        fs::read(&config.state_path).unwrap(),
        state_bytes,
        "bootstrap must preserve acknowledged anchor"
    );
    emit_login(&mut runtime, "e2e-second");
    emit_login(&mut runtime, "e2e-second-b");
    wait_status(&mut runtime, |s| s.contains("success tx="));
    let second = saved(&config, &signing_pin);
    assert!(second.tx_id > reloaded.tx_id);
    drop(runtime);
    assert_self_events(data.path(), &second, 3);
    let (second_ordinal, second_key, second_value) =
        expected_entry(data.path(), host, "e2e-second");
    assert!(second_ordinal > first_ordinal);
    assert_eq!(
        second_ordinal,
        previous_count + 1,
        "replayed ordinal, not reset queue position"
    );
    let (_, second_key_b, second_value_b) = expected_entry(data.path(), host, "e2e-second-b");
    verify_server_entries(
        &mut oracle,
        &second,
        &signing_pin,
        &[
            (&second_key, &second_value),
            (&second_key_b, &second_value_b),
        ],
    );
    let history = oracle
        .verifiable_tx_by_id(second.tx_id, first.tx_id)
        .expect_sanitized("read restart history proof");
    oracle
        .verify_consistency(
            history.dual_proof.as_ref().unwrap(),
            first.tx_id,
            second.tx_id,
            first.tx_hash.as_slice().try_into().unwrap(),
            second.tx_hash.as_slice().try_into().unwrap(),
        )
        .expect_sanitized("authenticated saved-state continuity across restart");
    let all = records(data.path());
    let config_writes: Vec<_> = all
        .iter()
        .filter(|(_, record)| action(record) == "config_write")
        .collect();
    assert_eq!(config_writes.len(), 3);
    assert!(config_writes.iter().all(|(_, record)| record
        .get("who")
        .and_then(Json::as_str)
        .is_some_and(|who| who.starts_with("root:e2e-root@tty/session:"))));
    assert_eq!(
        all.iter()
            .filter(|(_, record)| action(record) == "audit_export_state_init")
            .count(),
        1
    );
    assert!(
        all.iter().all(|(line, _)| !line.contains(&token)),
        "no credentials in local audit"
    );
    assert!(!exporter.join("last_state.bin.tmp").exists());
    // A final real restart validates the complete final JSONL hash chain.
    let mut runtime = audit_export_runtime::start_configured_at(data.path())
        .unwrap()
        .unwrap();
    wait_status(&mut runtime, |s| {
        s.contains("last_result=ready") || s.contains("last_result=running")
    });
    drop(runtime);
    assert_eq!(saved(&config, &signing_pin), second);
    println!("native TLS lifecycle verified: five records in three verified batches, live Root batch reload, signed saved states, stable host/ordinal, two restarts; no telemetry publication claim");
}

/// Provision only the fixed fixture database, using the vendored v1.11.0
/// CreateDatabaseV2 tags. No user-supplied database name or production endpoint.
fn fixture_database(transport: &mut impl GrpcTransport, token: &str) -> String {
    select_database(transport, token, "smallaios_audit", true)
}

/// Name for a database that one test run creates: a fixed prefix plus this
/// run's clock suffix, never user-supplied. immudb accepts lowercase letters,
/// digits and `_` (v1.11.0 `isValidDBName`), and `purpose` stays within them.
fn fresh_database_name(purpose: &str) -> String {
    assert!(purpose
        .bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte == b'_'));
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after the Unix epoch")
        .as_nanos();
    format!("smallaios_{purpose}_{nanos:x}")
}

/// Create `name` without `ifNotExists`, so the server refuses a name that
/// already exists: the database is new, empty and created with immudb's
/// default settings, including its 1,024-entry transaction limit. Returns
/// the database-scoped token. Never used for `smallaios_audit` or `defaultdb`.
fn create_fresh_database(transport: &mut impl GrpcTransport, token: &str, name: &str) -> String {
    assert!(name.starts_with("smallaios_") && name != "smallaios_audit");
    select_database(transport, token, name, false)
}

fn select_database(
    transport: &mut impl GrpcTransport,
    token: &str,
    name: &str,
    if_not_exists: bool,
) -> String {
    let mut database = Vec::new();
    encode_key(1, WireType::Len, &mut database);
    encode_len_delim(name.as_bytes(), &mut database);
    let mut create = database.clone();
    if if_not_exists {
        encode_key(3, WireType::Varint, &mut create);
        create.push(1); // ifNotExists
    }
    let headers = [
        Header::new("content-type", "application/grpc"),
        Header::new("te", "trailers"),
        Header::new("authorization", format!("Bearer {token}")),
    ];
    let mut selected = None;
    for (method, body) in [("CreateDatabaseV2", create), ("UseDatabase", database)] {
        let mut frame = vec![0];
        frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
        frame.extend_from_slice(&body);
        let response = transport
            .unary_call(
                &format!("/immudb.schema.ImmuService/{method}"),
                &headers,
                &frame,
            )
            .expect("fixture database RPC transport");
        assert_eq!(
            response.grpc_status(),
            0,
            "fixture database RPC status for {method}"
        );
        assert!(response.body.len() >= 5);
        assert_eq!(response.body[0], 0);
        assert_eq!(
            u32::from_be_bytes(response.body[1..5].try_into().unwrap()) as usize,
            response.body.len() - 5
        );
        if method == "UseDatabase" {
            let body = &response.body[5..];
            let mut cursor = 0;
            assert_eq!(decode_key(body, &mut cursor).unwrap(), (1, WireType::Len));
            let bytes = decode_len_delim(body, &mut cursor, 8192).expect("bounded database token");
            selected = Some(
                std::str::from_utf8(bytes)
                    .expect("database token UTF-8")
                    .to_owned(),
            );
        }
    }
    selected.expect("selected fixture database")
}

/// One production request is one immudb transaction, which by default holds
/// at most 1,024 entries (D23 addendum). With `batch_size` far above that and
/// an interval longer than the emission, only the cap can cut a batch, so
/// 2,048 records must commit as exactly two verified 1,024-entry transactions
/// in FIFO order, without a halt. A new database keeps the count exact.
#[test]
#[ignore = "requires explicitly provisioned pinned local immudb TLS fixture"]
fn production_batches_respect_server_entry_limit() {
    const RECORDS: usize = 2 * MAX_TX_ENTRIES_PER_REQUEST;
    let port = input("SMALLAIOS_AUDIT_E2E_PORT")
        .parse::<u16>()
        .expect("numeric loopback port");
    assert_ne!(port, 0);
    let ca = fs::read(input("SMALLAIOS_AUDIT_E2E_CA_PEM")).expect("public fixture CA");
    let tls_pin = input("SMALLAIOS_AUDIT_E2E_TLS_PIN");
    let state_pin = input("SMALLAIOS_AUDIT_E2E_STATE_PIN");
    let _ = digest(&tls_pin);
    let signing_pin = digest(&state_pin);
    let data = tempfile::TempDir::new().expect("isolated entry-limit data root");
    audit_export_runtime::ensure_directory(data.path()).unwrap();
    let exporter = data.path().join("audit_export");
    audit_export_runtime::ensure_directory(&exporter).unwrap();
    let trust = exporter.join("ca.pem");
    private_write(&trust, &ca);
    let config = Config {
        enabled: true,
        endpoint: format!("https://localhost:{port}"),
        database: fresh_database_name("entry_split"),
        token_path: exporter.join("immudb.token").display().to_string(),
        state_path: exporter.join("last_state.bin").display().to_string(),
        trust_store_path: trust.display().to_string(),
        server_pubkey_fingerprint: tls_pin,
        state_signing_pubkey_fingerprint: state_pin,
        batch_size: 10_000,
        batch_interval_ms: 60_000,
        backoff_initial_ms: 100,
        backoff_cap_ms: 1000,
        include_actions: vec!["auth_login".into()],
        ..Config::default()
    };
    config.validate().expect("valid real exporter config");
    let stream = connect_immudb(&config).expect("pinned native TLS entry-limit fixture");
    let mut transport = TlsGrpcTransport::new(stream, format!("localhost:{port}"));
    let token = fixture_login(&mut transport);
    let token = create_fresh_database(&mut transport, &token, &config.database);
    private_write(Path::new(&config.token_path), token.as_bytes());
    private_write(
        &exporter.join("immudb.toml"),
        config.to_toml_string().as_bytes(),
    );
    let mut oracle_store = NoWrites;
    let mut oracle = ImmudbClient::new(
        &mut transport,
        &mut oracle_store,
        token.clone(),
        config.database.clone(),
    );
    let initial = oracle
        .current_state()
        .expect_sanitized("new database initial signed state");
    assert_eq!(initial.db, config.database);
    assert_eq!(initial.tx_id, 0, "a new database has no transactions");
    verify_signed_state(&initial, &signing_pin).expect("independent initial signing identity");

    let mut runtime = audit_export_runtime::start_configured_at(data.path())
        .unwrap()
        .unwrap();
    wait_status(&mut runtime, |s| {
        s.contains("last_result=ready") || s.contains("last_result=running")
    });
    let host = host_id(data.path());
    let started = Instant::now();
    for index in 0..RECORDS {
        emit_login(&mut runtime, &format!("split-{index:04}"));
    }
    let emitted_in = started.elapsed();
    // Only a record that waited a whole interval could cut a short batch.
    assert!(
        emitted_in < Duration::from_millis(config.batch_interval_ms),
        "emitting {RECORDS} records took {emitted_in:?}, longer than batch_interval_ms"
    );
    let drain_started = Instant::now();
    let last = loop {
        if Path::new(&config.state_path).exists() {
            let candidate = saved(&config, &signing_pin);
            if candidate.tx_id >= 2 {
                break candidate;
            }
        }
        let current = status(&mut runtime);
        assert!(
            !current.contains("HALT"),
            "sanitized entry-limit status: {current}"
        );
        assert!(
            drain_started.elapsed() < WAIT_LIMIT,
            "two capped batches did not persist; sanitized status: {current}"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    drop(runtime); // joins the sole writer; nothing remains pending
    assert_eq!(
        last.tx_id, 2,
        "2,048 records commit as exactly two transactions"
    );
    assert_eq!(saved(&config, &signing_pin), last);
    let current = oracle
        .current_state()
        .expect_sanitized("entry-limit final signed state");
    verify_signed_state(&current, &signing_pin).expect("independent final signing identity");
    assert_eq!(
        current.tx_id, 2,
        "no further transaction after the two batches"
    );
    assert_self_events(data.path(), &last, 2);

    // Expected server entries, in local FIFO (ordinal) order.
    let mut expected = Vec::with_capacity(RECORDS);
    for (index, (line, object)) in records(data.path()).iter().enumerate() {
        if action(object) != "auth_login" {
            continue;
        }
        let who = object.get("who").and_then(Json::as_str).unwrap();
        assert!(
            who.contains(&format!(":split-{:04}@tty/session:", expected.len())),
            "ordered unique source records"
        );
        let (key, value) = expected_login((index + 1) as u64, host, line, object);
        let mut encoded_key = vec![0]; // pinned database plain-key domain
        encoded_key.extend_from_slice(&key);
        let mut encoded_value = vec![0]; // pinned database plain-value domain
        encoded_value.extend_from_slice(&value);
        expected.push((encoded_key, sha256(&encoded_value), encoded_value.len()));
    }
    assert_eq!(expected.len(), RECORDS);
    let mut previous_alh = initial.tx_hash.clone();
    for (tx_id, prefix) in (1..=2u64).zip(expected.chunks(MAX_TX_ENTRIES_PER_REQUEST)) {
        let response = oracle
            .verifiable_tx_by_id(tx_id, tx_id)
            .expect_sanitized("read back a capped transaction");
        let tx = response.tx.as_ref().unwrap();
        let header = tx.header.as_ref().unwrap();
        assert_eq!(header.id, tx_id);
        assert_eq!(header.prev_alh, previous_alh, "read-back ALH chain");
        let alh = verify_tx(tx).expect("capped transaction Eh and ALH");
        previous_alh = alh.to_vec();
        verify_signed_state(
            &ImmutableState {
                db: config.database.clone(),
                tx_id,
                tx_hash: alh.to_vec(),
                signature: response.signature,
            },
            &signing_pin,
        )
        .expect("independent signature for each capped transaction");
        assert_eq!(
            tx.entries.len(),
            MAX_TX_ENTRIES_PER_REQUEST,
            "transaction {tx_id} holds one full capped batch"
        );
        let mut wanted: BTreeMap<_, _> = prefix
            .iter()
            .map(|(key, hash, len)| (key.clone(), (*hash, *len)))
            .collect();
        for entry in &tx.entries {
            let (value_hash, value_len) = wanted
                .remove(&entry.key)
                .expect("the next FIFO records, no unrelated write");
            assert_eq!(entry.h_value, value_hash);
            assert_eq!(entry.v_len as usize, value_len);
        }
        assert!(wanted.is_empty());
    }
    assert_eq!(
        previous_alh, last.tx_hash,
        "read-back chain reaches the saved authenticated anchor"
    );
    println!(
        "ENTRY_SPLIT_VERIFIED database={} records={RECORDS} transactions=2 entries_per_transaction={MAX_TX_ENTRIES_PER_REQUEST} batch_size={} emitted_ms={}",
        config.database,
        config.batch_size,
        emitted_in.as_millis()
    );
}

/// Control for the cap itself, in a database this test creates (immudb's
/// default per-database settings): the pinned server commits a VerifiableSet
/// of exactly 1,024 entries and rejects 1,025 with gRPC status UNKNOWN (2),
/// which the client classifies as a non-retryable failure, so the production
/// worker halts with `audit_export_decode_failure` instead of retrying. The
/// rejected request commits nothing and leaves the saved anchor unchanged.
#[test]
#[ignore = "requires explicitly provisioned pinned local immudb TLS fixture"]
fn immudb_default_entry_limit_controls() {
    let port = input("SMALLAIOS_AUDIT_E2E_PORT")
        .parse::<u16>()
        .expect("numeric loopback port");
    assert_ne!(port, 0);
    let signing_pin = digest(&input("SMALLAIOS_AUDIT_E2E_STATE_PIN"));
    let local = tempfile::TempDir::new().expect("private entry-limit state");
    audit_export_runtime::ensure_directory(local.path()).unwrap();
    let config = Config {
        enabled: true,
        endpoint: format!("https://localhost:{port}"),
        database: fresh_database_name("entry_limit"),
        trust_store_path: input("SMALLAIOS_AUDIT_E2E_CA_PEM"),
        server_pubkey_fingerprint: input("SMALLAIOS_AUDIT_E2E_TLS_PIN"),
        state_signing_pubkey_fingerprint: input("SMALLAIOS_AUDIT_E2E_STATE_PIN"),
        state_path: local
            .path()
            .join("entry-limit-anchor.bin")
            .display()
            .to_string(),
        ..Config::default()
    };
    config.validate().unwrap();
    let stream = connect_immudb(&config).expect("pinned native TLS entry-limit control");
    let mut transport = TlsGrpcTransport::new(stream, format!("localhost:{port}"));
    let token = fixture_login(&mut transport);
    let token = create_fresh_database(&mut transport, &token, &config.database);
    let entries = |label: &str, count: usize| -> Vec<KeyValue> {
        (0..count)
            .map(|index| KeyValue {
                key: format!("entry-limit/{label}/{index:05}").into_bytes(),
                value: b"x".to_vec(),
                metadata: None,
            })
            .collect()
    };
    let mut store = audit_export_runtime::FilesystemStateStore::new(&config.state_path);
    let client = ImmudbClient::new(
        &mut transport,
        &mut store,
        token.clone(),
        config.database.clone(),
    );
    let mut writer = VerifiedWriter::open(client, signing_pin)
        .expect_sanitized("authenticate the new entry-limit database");
    assert_eq!(
        writer.observed_tx_id(),
        0,
        "the control needs a new database"
    );
    let accepted = writer
        .write(entries("accept", MAX_TX_ENTRIES_PER_REQUEST))
        .expect_sanitized("a transaction of exactly 1,024 entries");
    assert_eq!(accepted.tx_id, 1);
    // Match without formatting the error: its server message is untrusted.
    let status = match writer.write(entries("reject", MAX_TX_ENTRIES_PER_REQUEST + 1)) {
        Ok(_) => panic!("the server committed 1,025 entries in one transaction"),
        Err(ClientError::Grpc { status, class, .. }) => {
            assert_eq!(status, 2, "1,025 entries must fail with gRPC UNKNOWN");
            assert_eq!(class, RetryClass::HardFail);
            status
        }
        Err(_) => panic!("1,025 entries failed without a gRPC status; client details withheld"),
    };
    assert_eq!(GrpcStatus(status).classify(), RetryClass::HardFail);
    assert_eq!(
        writer.state(),
        Some(&accepted),
        "rejection keeps the saved anchor"
    );
    assert_eq!(writer.observed_tx_id(), 1);
    drop(writer);
    let mut oracle_store = NoWrites;
    let mut oracle = ImmudbClient::new(
        &mut transport,
        &mut oracle_store,
        token,
        config.database.clone(),
    );
    let current = oracle
        .current_state()
        .expect_sanitized("state after the rejected request");
    verify_signed_state(&current, &signing_pin).expect("independent signing identity");
    assert_eq!(current.tx_id, 1, "the rejected request committed nothing");
    println!(
        "ENTRY_LIMIT_VERIFIED database={} accepted_entries={MAX_TX_ENTRIES_PER_REQUEST} rejected_entries={} grpc_status={status} class=HardFail",
        config.database,
        MAX_TX_ENTRIES_PER_REQUEST + 1
    );
}

/// The one-operator Relu model of `test_full_inference_e2e.rs`: input `x` and
/// output `y`, both float32 `[3, 4, 5]`.
const RELU_MODEL: &[u8] = &[
    0x08, 0x07, 0x12, 0x0c, 0x62, 0x61, 0x63, 0x6b, 0x65, 0x6e, 0x64, 0x2d, 0x74, 0x65, 0x73, 0x74,
    0x3a, 0x4b, 0x0a, 0x0c, 0x0a, 0x01, 0x78, 0x12, 0x01, 0x79, 0x22, 0x04, 0x52, 0x65, 0x6c, 0x75,
    0x12, 0x09, 0x74, 0x65, 0x73, 0x74, 0x5f, 0x72, 0x65, 0x6c, 0x75, 0x5a, 0x17, 0x0a, 0x01, 0x78,
    0x12, 0x12, 0x0a, 0x10, 0x08, 0x01, 0x12, 0x0c, 0x0a, 0x02, 0x08, 0x03, 0x0a, 0x02, 0x08, 0x04,
    0x0a, 0x02, 0x08, 0x05, 0x62, 0x17, 0x0a, 0x01, 0x79, 0x12, 0x12, 0x0a, 0x10, 0x08, 0x01, 0x12,
    0x0c, 0x0a, 0x02, 0x08, 0x03, 0x0a, 0x02, 0x08, 0x04, 0x0a, 0x02, 0x08, 0x05, 0x42, 0x04, 0x0a,
    0x00, 0x10, 0x09,
];

const SERVICE_ACTIONS: [&str; 5] = [
    "container_start",
    "model_load",
    "container_ready",
    "http_request_summary",
    "container_stop",
];

/// The real `smallaios-container` Linux binary, in the container that
/// run_immudb_lifecycle.sh created and this test starts and stops.
struct HttpService {
    name: String,
    address: String,
    data: PathBuf,
}

impl HttpService {
    fn from_runner() -> Self {
        let name = input("SMALLAIOS_AUDIT_HTTP_CONTAINER");
        let id = name
            .strip_prefix("smallaios-audit-http-")
            .expect("lifecycle runner container name");
        assert_eq!(
            docker(
                &[
                    "inspect",
                    "--format",
                    "{{index .Config.Labels \"smallaios.disposable-lifecycle\"}} {{.State.Status}}"
                ],
                &name
            ),
            format!("{id} created"),
            "only this run's new container"
        );
        let port = input("SMALLAIOS_AUDIT_HTTP_PORT").parse::<u16>().unwrap();
        Self {
            address: format!("127.0.0.1:{port}"),
            data: PathBuf::from(input("SMALLAIOS_AUDIT_HTTP_DATA")),
            name,
        }
    }

    fn start(&self) {
        docker(&["start"], &self.name);
        let started = Instant::now();
        while !self
            .try_request("GET /healthz", "")
            .is_ok_and(|response| response.starts_with("HTTP/1.1 200"))
        {
            assert_eq!(
                docker(&["inspect", "--format", "{{.State.Running}}"], &self.name),
                "true",
                "the enabled service exited during startup"
            );
            assert!(started.elapsed() < WAIT_LIMIT, "HTTP service readiness");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// SIGTERM, then the exit code: 137 would mean Docker had to kill it.
    fn stop(&self) {
        docker(&["stop", "--time", "20"], &self.name);
        assert_eq!(
            docker(
                &[
                    "inspect",
                    "--format",
                    "{{.State.Running}} {{.State.ExitCode}}"
                ],
                &self.name
            ),
            "false 0",
            "graceful service exit"
        );
    }

    fn try_request(&self, line: &str, body: &str) -> std::io::Result<String> {
        let mut stream = TcpStream::connect(&self.address)?;
        stream.set_read_timeout(Some(WAIT_LIMIT))?;
        write!(
            stream,
            "{line} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer SENTINEL-HEADER\r\n\
             X-Sentinel: SENTINEL-HEADER\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )?;
        let mut response = String::new();
        stream.read_to_string(&mut response)?;
        Ok(response)
    }

    fn request(&self, line: &str, body: &str, status: u16) -> String {
        let response = self.try_request(line, body).expect("HTTP exchange");
        assert!(
            response.starts_with(&format!("HTTP/1.1 {status} ")),
            "{line}: {response}"
        );
        response
    }

    /// Real inference through the executor, carrying a prompt sentinel.
    fn infer(&self) {
        let body = format!(
            r#"{{"model":"relu","prompt":"SENTINEL-PROMPT","inputs":{{"x":{{"shape":[3,4,5],"dtype":"float32","data":[{}]}}}}}}"#,
            vec!["-1.5,2.5"; 30].join(",")
        );
        let response = self.request("POST /v1/inference", &body, 200);
        assert!(response.contains("[0,2.5,0,2.5,"), "{response}");
    }

    fn service_records(&self) -> Vec<(u64, String, Json)> {
        (1..)
            .zip(records(&self.data))
            .map(|(ordinal, (line, record))| (ordinal, line, record))
            .filter(|(_, _, record)| SERVICE_ACTIONS.contains(&action(record)))
            .collect()
    }
}

fn extra_u64(record: &Json, key: &str) -> u64 {
    let extra = record.get("extra").expect("service record extra");
    extra.get(key).and_then(Json::as_u64).unwrap()
}

fn extra_str<'a>(record: &'a Json, key: &str) -> &'a str {
    let extra = record.get("extra").expect("service record extra");
    extra.get(key).and_then(Json::as_str).unwrap()
}

/// `route`, `model`, then requests by outcome; checks the exact field set.
fn summary(record: &Json) -> (&str, &str, [u64; 4]) {
    let Some(Json::Object(extra)) = record.get("extra") else {
        panic!("summary extra");
    };
    assert_eq!(
        extra.keys().map(String::as_str).collect::<Vec<_>>(),
        [
            "aborted",
            "client_error",
            "latency_us_max",
            "latency_us_total",
            "model",
            "ok",
            "route",
            "server_error",
            "window_end_ns",
            "window_start_ns"
        ]
    );
    assert!(extra_u64(record, "latency_us_max") <= extra_u64(record, "latency_us_total"));
    (
        extra_str(record, "route"),
        extra_str(record, "model"),
        ["ok", "client_error", "server_error", "aborted"].map(|key| extra_u64(record, key)),
    )
}

fn expected_service_record(
    ordinal: u64,
    host: HostId,
    line: &str,
    object: &Json,
) -> (Vec<u8>, Vec<u8>) {
    assert_eq!(object.get("who").and_then(Json::as_str), Some("kernel"));
    assert_eq!(object.get("surface").and_then(Json::as_str), Some("kernel"));
    let action = match object.get("extra") {
        None => AuditAction::ModelLoad {
            name: object.get("model").and_then(Json::as_str).unwrap().into(),
        },
        Some(Json::Object(extra)) => AuditAction::CustomWithExtra {
            name: action(object).into(),
            extra: extra
                .iter()
                .map(|(key, value)| {
                    let value = match value {
                        Json::String(text) => JsonValue::string(text.clone()),
                        number => JsonValue::UInt(number.as_u64().expect("unsigned count")),
                    };
                    (key.clone(), value)
                })
                .collect(),
        },
        other => panic!("service record extra: {other:?}"),
    };
    expected_record(ordinal, host, line, object, action)
}

/// Read one stored value back with immudb's plain `Get`.
fn stored_value(
    transport: &mut impl GrpcTransport,
    token: &str,
    key: &[u8],
    tx_id: u64,
) -> Vec<u8> {
    let mut request = Vec::new();
    encode_key(1, WireType::Len, &mut request);
    encode_len_delim(key, &mut request);
    let mut frame = vec![0];
    frame.extend_from_slice(&(request.len() as u32).to_be_bytes());
    frame.extend_from_slice(&request);
    let response = transport
        .unary_call(
            "/immudb.schema.ImmuService/Get",
            &[
                Header::new("content-type", "application/grpc"),
                Header::new("te", "trailers"),
                Header::new("authorization", format!("Bearer {token}")),
            ],
            &frame,
        )
        .expect("read-back Get transport");
    assert_eq!(response.grpc_status(), 0, "read-back Get status");
    // schema.proto Entry: tx = 1, key = 2, value = 3.
    let body = &response.body[5..];
    let mut cursor = 0;
    assert_eq!(
        decode_key(body, &mut cursor).unwrap(),
        (1, WireType::Varint)
    );
    assert_eq!(decode_varint(body, &mut cursor).unwrap(), tx_id);
    assert_eq!(decode_key(body, &mut cursor).unwrap(), (2, WireType::Len));
    assert_eq!(
        decode_len_delim(body, &mut cursor, body.len()).unwrap(),
        key
    );
    assert_eq!(decode_key(body, &mut cursor).unwrap(), (3, WireType::Len));
    decode_len_delim(body, &mut cursor, body.len())
        .unwrap()
        .to_vec()
}

/// Authenticate every transaction of the service's own database up to the
/// saved anchor. It must hold exactly the local service records, each once,
/// under its exact key with its exact wrapped value. Returns the anchor.
fn verify_service_export(
    config: &Config,
    port: u16,
    token: &str,
    signing_pin: &[u8; 32],
    service: &HttpService,
) -> PersistedState {
    let host = host_id(&service.data);
    let mut wanted: BTreeMap<Vec<u8>, Vec<u8>> = service
        .service_records()
        .iter()
        .map(|(ordinal, line, record)| expected_service_record(*ordinal, host, line, record))
        .collect();
    let anchor = saved(config, signing_pin);
    let stream = connect_immudb(config).expect("pinned native TLS read-back");
    let mut transport = TlsGrpcTransport::new(stream, format!("localhost:{port}"));
    let mut previous_alh = None;
    for tx_id in 1..=anchor.tx_id {
        let mut store = NoWrites;
        let mut oracle = ImmudbClient::new(
            &mut transport,
            &mut store,
            token.to_owned(),
            config.database.clone(),
        );
        if tx_id == 1 {
            let current = oracle.current_state().expect_sanitized("signed state");
            verify_signed_state(&current, signing_pin).expect("independent signing pin");
            assert_eq!(current.tx_id, anchor.tx_id, "no other transaction");
        }
        let response = oracle
            .verifiable_tx_by_id(tx_id, tx_id)
            .expect_sanitized("read back a service transaction");
        let tx = response.tx.as_ref().unwrap();
        let alh = verify_tx(tx).expect("service transaction Eh and ALH");
        if let Some(previous) = previous_alh.replace(alh.to_vec()) {
            assert_eq!(tx.header.as_ref().unwrap().prev_alh, previous);
        }
        for entry in &tx.entries {
            let key = entry.key.strip_prefix(&[0]).expect("plain key domain");
            let value = wanted
                .remove(key)
                .expect("a local service record, exported once");
            let mut encoded = vec![0]; // pinned database plain-value domain
            encoded.extend_from_slice(&value);
            assert_eq!(entry.h_value, sha256(&encoded));
            assert_eq!(entry.v_len as usize, encoded.len());
            let stored = stored_value(&mut transport, token, key, tx_id);
            assert_eq!(stored, value, "exact wrapped value");
            for bytes in [key, &stored] {
                let text = std::str::from_utf8(bytes).expect("exported UTF-8");
                assert!(!text.contains("SENTINEL"), "exported request content");
            }
        }
    }
    assert!(wanted.is_empty(), "every service record reached immudb");
    assert_eq!(previous_alh.as_deref(), Some(anchor.tx_hash.as_slice()));
    anchor
}

/// Task 10.6: the real Linux service binary, enabled with the default filters
/// and batching, serves real HTTP requests in two consecutive runs over one
/// `/data`. The binary has no clock override, so the first run waits for one
/// real 60 s summary window; the second relies on the final partial window.
#[test]
#[ignore = "requires the lifecycle runner's immudb fixture and HTTP service container"]
fn http_service_records_reach_immudb_across_restart() {
    let port = input("SMALLAIOS_AUDIT_E2E_PORT")
        .parse::<u16>()
        .expect("numeric loopback port");
    assert_ne!(port, 0);
    let signing_pin = digest(&input("SMALLAIOS_AUDIT_E2E_STATE_PIN"));
    let service = HttpService::from_runner();
    let models = PathBuf::from(input("SMALLAIOS_AUDIT_HTTP_MODELS"));
    private_write(&models.join("relu.onnx"), RELU_MODEL);
    private_write(&models.join("rejected.onnx"), b"not a model");
    let exporter = service.data.join("audit_export");
    audit_export_runtime::ensure_directory(&service.data).unwrap();
    audit_export_runtime::ensure_directory(&exporter).unwrap();
    let trust = exporter.join("ca.pem");
    private_write(
        &trust,
        &fs::read(input("SMALLAIOS_AUDIT_E2E_CA_PEM")).expect("public fixture CA"),
    );
    // As this test sees the fixture; the service uses its own paths and port.
    let config = Config {
        enabled: true,
        endpoint: format!("https://localhost:{port}"),
        database: fresh_database_name("http_service"),
        token_path: exporter.join("immudb.token").display().to_string(),
        state_path: exporter.join("last_state.bin").display().to_string(),
        trust_store_path: trust.display().to_string(),
        server_pubkey_fingerprint: input("SMALLAIOS_AUDIT_E2E_TLS_PIN"),
        state_signing_pubkey_fingerprint: input("SMALLAIOS_AUDIT_E2E_STATE_PIN"),
        ..Config::default()
    };
    config.validate().expect("valid real exporter config");
    let token = {
        let stream = connect_immudb(&config).expect("pinned native TLS HTTP-service fixture");
        let mut transport = TlsGrpcTransport::new(stream, format!("localhost:{port}"));
        let token = fixture_login(&mut transport);
        create_fresh_database(&mut transport, &token, &config.database)
    };
    private_write(Path::new(&config.token_path), token.as_bytes());
    let service_config = Config {
        // The service shares the server's network namespace.
        endpoint: "https://localhost:3322".into(),
        token_path: "/data/audit_export/immudb.token".into(),
        state_path: "/data/audit_export/last_state.bin".into(),
        trust_store_path: "/data/audit_export/ca.pem".into(),
        ..config.clone()
    };
    private_write(
        &exporter.join("immudb.toml"),
        service_config.to_toml_string().as_bytes(),
    );

    service.start();
    let serving = Instant::now();
    service.infer();
    service.infer();
    service.request("POST /v1/inference", r#"{"model":"SENTINEL-MODEL"}"#, 404);
    service.request("GET /v1/models/SENTINEL-PATH", "", 404);
    service.request("GET /SENTINEL-UNMATCHED?q=SENTINEL-QUERY", "", 404);
    // Count in the raw text: a line may be half written while this reads it.
    let log = service.data.join("audit/log.jsonl");
    let summaries = || {
        let text = fs::read_to_string(&log).unwrap();
        text.matches("\"http_request_summary\"").count()
    };
    while summaries() < 4 {
        assert!(
            serving.elapsed() < Duration::from_secs(60) + WAIT_LIMIT,
            "the first summary window did not close"
        );
        std::thread::sleep(Duration::from_millis(250));
    }
    service.infer();
    service.stop();
    let first = verify_service_export(&config, port, &token, &signing_pin, &service);
    let first_run = service.service_records();

    service.start();
    service.infer();
    service.stop();
    let second = verify_service_export(&config, port, &token, &signing_pin, &service);
    assert!(second.tx_id > first.tx_id);
    let all = service.service_records();
    assert_eq!(all[..first_run.len()], first_run, "restart only appends");
    let second_run = &all[first_run.len()..];

    let relu = |ok| ("POST /v1/inference", "relu", [ok, 0, 0, 0]);
    let runs: [(&[_], &[_]); 2] = [
        (
            &first_run,
            &[
                ("POST /v1/inference", "-", [0, 1, 0, 0]),
                relu(2),
                ("GET /v1/models/", "-", [0, 1, 0, 0]),
                ("unmatched", "-", [0, 1, 0, 0]),
                relu(1),
            ],
        ),
        (second_run, &[relu(1)]),
    ];
    for (run, summaries) in runs {
        let mut actions = vec![
            "container_start",
            "model_load",
            "model_load",
            "container_ready",
        ];
        actions.resize(actions.len() + summaries.len(), "http_request_summary");
        actions.push("container_stop");
        let run: Vec<&Json> = run.iter().map(|(_, _, record)| record).collect();
        assert_eq!(run.iter().map(|r| action(r)).collect::<Vec<_>>(), actions);
        let code = |record: &Json| record.get("code").and_then(Json::as_int).unwrap();
        assert_eq!(extra_str(run[0], "version"), env!("CARGO_PKG_VERSION"));
        assert_eq!(extra_str(run[0], "gpu_backend"), "cpu");
        assert_eq!(extra_str(run[0], "bus_backend"), "none");
        for (record, (model, expected)) in run[1..3].iter().zip([("rejected", -22), ("relu", 0)]) {
            assert_eq!(record.get("model").and_then(Json::as_str), Some(model));
            assert_eq!(code(record), expected);
        }
        assert_eq!(extra_u64(run[3], "models_discovered"), 2);
        assert_eq!(extra_u64(run[3], "models_serving"), 1);
        assert_eq!(extra_u64(run[3], "port"), 8080);
        let counted: Vec<_> = run[4..run.len() - 1].iter().map(|r| summary(r)).collect();
        assert_eq!(counted, summaries);
        let stop = run[run.len() - 1];
        assert_eq!((extra_str(stop, "reason"), code(stop)), ("signal", 0));
    }
    // The timer closed the first window; the second one continues it.
    let window = |index: usize| {
        let record = &first_run[index].2;
        ["window_start_ns", "window_end_ns"].map(|key| extra_u64(record, key))
    };
    let [opened, closed] = window(4);
    let window_ms = (closed - opened) / 1_000_000;
    assert!((59_000..75_000).contains(&window_ms), "{window_ms} ms");
    assert_eq!(window(8)[0], closed);

    let log = fs::read_to_string(log).unwrap();
    assert!(!log.contains("SENTINEL"), "request content in local audit");
    assert!(!log.contains(&token), "no credentials in local audit");
    let all_local = records(&service.data);
    for pair in all_local.windows(2) {
        assert_eq!(pair[1].1.get("prev_hash"), pair[0].1.get("hash"));
    }
    // Everything else in the log is an exporter self-record, none a failure.
    for (_, record) in &all_local {
        assert!(
            SERVICE_ACTIONS.contains(&action(record))
                || [
                    "audit_export_attempt",
                    "audit_export_state_init",
                    "immudb_state"
                ]
                .contains(&action(record)),
            "unexpected local record {}",
            action(record)
        );
    }
    println!(
        "HTTP_SERVICE_VERIFIED database={} runs=2 service_records={} transactions={} timer_window_ms={window_ms} binary=x86_64-unknown-linux-musl",
        config.database,
        all.len(),
        second.tx_id
    );
}

/// The immudb container of run_immudb_lifecycle.sh, and nothing else.
struct LifecycleServer {
    name: String,
}

impl LifecycleServer {
    fn from_runner() -> Self {
        let name = input("SMALLAIOS_AUDIT_RESTART_CONTAINER");
        let id = name
            .strip_prefix("smallaios-audit-lifecycle-")
            .expect("lifecycle runner container name");
        let server = Self { name: name.clone() };
        assert_eq!(
            server.inspect(
                "{{index .Config.Labels \"smallaios.disposable-lifecycle\"}} {{.Config.Image}} {{.State.Status}}"
            ),
            format!("{id} {DISPOSABLE_IMAGE} running"),
            "only this run's new container"
        );
        server
    }

    fn inspect(&self, format: &str) -> String {
        docker(&["inspect", "--format", format], &self.name)
    }

    /// Docker may publish another ephemeral loopback port after a restart.
    fn port(&self) -> u16 {
        let address = self.inspect(
            "{{with index (index .NetworkSettings.Ports \"3322/tcp\") 0}}{{.HostIp}} {{.HostPort}}{{end}}",
        );
        let port = address
            .strip_prefix("127.0.0.1 ")
            .expect("loopback-only port");
        port.parse().expect("numeric owned loopback port")
    }
}

/// A loopback TCP forwarder with one fixed port in front of the server, like
/// the port forwarder or TLS-passthrough proxy of a real deployment: while its
/// upstream port is 0 it accepts every connection and closes it at once.
struct Relay {
    port: u16,
    upstream: Arc<AtomicU16>,
    refused: Arc<AtomicUsize>,
}

impl Relay {
    fn start(upstream: u16) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("relay listener");
        let relay = Self {
            port: listener.local_addr().unwrap().port(),
            upstream: Arc::new(AtomicU16::new(upstream)),
            refused: Arc::default(),
        };
        let (upstream, refused) = (Arc::clone(&relay.upstream), Arc::clone(&relay.refused));
        // Runs until the test process ends.
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let server = match upstream.load(Ordering::SeqCst) {
                    0 => None,
                    port => TcpStream::connect(("127.0.0.1", port)).ok(),
                };
                let Some(server) = server else {
                    refused.fetch_add(1, Ordering::SeqCst);
                    continue;
                };
                for (mut from, mut to) in [
                    (client.try_clone().unwrap(), server.try_clone().unwrap()),
                    (server, client),
                ] {
                    std::thread::spawn(move || {
                        let _ = std::io::copy(&mut from, &mut to);
                        let _ = to.shutdown(Shutdown::Write);
                    });
                }
            }
        });
        relay
    }
}

/// Every retained local record with its number, oldest file first. Requires
/// the hash chain to continue across the files.
fn rotated_records(data: &Path) -> Vec<(u64, String, Json)> {
    let audit = data.join("audit");
    let mut all: Vec<(u64, String, Json)> = Vec::new();
    let archives = (1..=99).rev().map(|n| format!("log.{n}.jsonl"));
    for name in archives.chain(["log.jsonl".into()]) {
        let Ok(text) = fs::read_to_string(audit.join(name)) else {
            continue;
        };
        for line in text.lines() {
            let object = json::decode(line.as_bytes()).expect("audit JSON");
            if let Some((_, _, previous)) = all.last() {
                assert_eq!(object.get("prev_hash"), previous.get("hash"));
            }
            all.push((all.len() as u64 + 1, line.to_owned(), object));
        }
    }
    all
}

/// Rotation during export: the local log moves through several files, also
/// across a process restart, while numbers, chain and delivery continue.
#[test]
#[ignore = "requires explicitly provisioned pinned local immudb TLS fixture"]
fn rotated_log_exports_every_record_once() {
    const PHASE: usize = 250;
    audit_export_runtime::rotate_logs_at(40 * 1024);
    let port = input("SMALLAIOS_AUDIT_E2E_PORT");
    let ca = fs::read(input("SMALLAIOS_AUDIT_E2E_CA_PEM")).expect("public fixture CA");
    let tls_pin = input("SMALLAIOS_AUDIT_E2E_TLS_PIN");
    let state_pin = input("SMALLAIOS_AUDIT_E2E_STATE_PIN");
    let signing_pin = digest(&state_pin);
    let data = tempfile::TempDir::new().expect("isolated rotation data root");
    audit_export_runtime::ensure_directory(data.path()).unwrap();
    let exporter = data.path().join("audit_export");
    audit_export_runtime::ensure_directory(&exporter).unwrap();
    let trust = exporter.join("ca.pem");
    private_write(&trust, &ca);
    let config = Config {
        enabled: true,
        endpoint: format!("https://localhost:{port}"),
        database: fresh_database_name("rotation"),
        token_path: exporter.join("immudb.token").display().to_string(),
        state_path: exporter.join("last_state.bin").display().to_string(),
        trust_store_path: trust.display().to_string(),
        server_pubkey_fingerprint: tls_pin,
        state_signing_pubkey_fingerprint: state_pin,
        batch_size: 16,
        batch_interval_ms: 100,
        include_actions: vec!["auth_login".into(), "audit_log_rotated".into()],
        ..Config::default()
    };
    config.validate().expect("valid real exporter config");
    let stream = connect_immudb(&config).expect("pinned native TLS rotation fixture");
    let mut transport = TlsGrpcTransport::new(stream, format!("localhost:{port}"));
    let token = fixture_login(&mut transport);
    let token = create_fresh_database(&mut transport, &token, &config.database);
    private_write(Path::new(&config.token_path), token.as_bytes());
    private_write(
        &exporter.join("immudb.toml"),
        config.to_toml_string().as_bytes(),
    );

    let start = || {
        audit_export_runtime::start_configured_at(data.path())
            .unwrap()
            .unwrap()
    };
    let expected = |host: HostId| {
        let mut expected = BTreeMap::new();
        for (ordinal, line, object) in rotated_records(data.path()) {
            let (key, value) = match action(&object) {
                "auth_login" => expected_login(ordinal, host, &line, &object),
                "audit_log_rotated" => {
                    let previous = extra_u64(&object, "previous_records");
                    assert_eq!(previous, ordinal - 1, "numbering across files");
                    let extra = BTreeMap::from([
                        ("previous_records".into(), JsonValue::UInt(previous)),
                        ("reason".into(), JsonValue::string("size")),
                    ]);
                    let name = "audit_log_rotated".into();
                    let action = AuditAction::CustomWithExtra { name, extra };
                    expected_record(ordinal, host, &line, &object, action)
                }
                _ => continue,
            };
            let position = expected.len();
            assert!(expected.insert(key, (position, value)).is_none());
        }
        expected
    };
    let mut runs = Vec::new();
    for run in 0..2 {
        let mut runtime = start();
        wait_status(&mut runtime, |s| s.contains("last_result=running"));
        for number in 0..PHASE {
            emit_login(&mut runtime, &format!("rotation-{run}-{number:04}"));
            std::thread::sleep(Duration::from_millis(4));
        }
        // Delivery itself appends records, which can rotate the log once more.
        // The set of expected keys is final when the log stops growing.
        // Until then, look at sizes only: files move while they are read.
        let sizes = || {
            let mut sizes: Vec<_> = fs::read_dir(data.path().join("audit"))
                .unwrap()
                .filter_map(|entry| Some(entry.ok()?.metadata().ok()?.len()))
                .collect();
            sizes.sort_unstable();
            sizes
        };
        let (started, mut quiet, mut last) = (Instant::now(), Instant::now(), Vec::new());
        while quiet.elapsed() < Duration::from_secs(1) {
            let now = sizes();
            if now != last {
                (last, quiet) = (now, Instant::now());
            }
            assert!(started.elapsed() < WAIT_LIMIT, "the log becomes quiet");
            std::thread::sleep(Duration::from_millis(50));
        }
        let wanted = expected(host_id(data.path()));
        let (last, _, entries) = read_back_fifo(
            &mut transport,
            &token,
            &config,
            &signing_pin,
            &wanted,
            &mut runtime,
        );
        assert_eq!(entries, wanted.len(), "nothing was sent twice");
        let exported = (last.tx_id, wanted.len());
        runs.push(exported);
        drop(runtime);
    }
    let all = rotated_records(data.path());
    let count = |verb: &str| all.iter().filter(|(_, _, r)| action(r) == verb).count();
    let rotations = count("audit_log_rotated");
    assert!(rotations >= 3, "several rotations: {rotations}");
    assert_eq!(count("auth_login"), 2 * PHASE);
    for verb in ["audit_export_overflow", "audit_export_proof_failure"] {
        assert_eq!(count(verb), 0, "{verb}");
    }
    println!(
        "ROTATION_VERIFIED database={} logins={} rotations={rotations} local_records={} exported={} transactions={} restarts=1",
        config.database,
        2 * PHASE,
        all.len(),
        runs[1].1,
        runs[1].0
    );
}

/// A real server restart in the middle of a steady export, as an operator
/// sees it. During the outage the exporter backs off, including connections
/// closed inside the TLS handshake. immudb v1.11.0 forgets its login sessions
/// when it restarts, so the reconnected exporter halts on gRPC status 2 and
/// makes no attempt with the old token again. A new token at the same path
/// then resumes export in the same process, without a configuration change:
/// it authenticates the saved state and delivers every pending record in FIFO
/// key order.
#[test]
#[ignore = "requires the lifecycle runner's own immudb container, which it restarts"]
fn production_export_survives_server_restart() {
    const PHASE: usize = 200;
    let server = LifecycleServer::from_runner();
    let relay = Relay::start(server.port());
    let ca = fs::read(input("SMALLAIOS_AUDIT_E2E_CA_PEM")).expect("public fixture CA");
    let tls_pin = input("SMALLAIOS_AUDIT_E2E_TLS_PIN");
    let state_pin = input("SMALLAIOS_AUDIT_E2E_STATE_PIN");
    let _ = digest(&tls_pin);
    let signing_pin = digest(&state_pin);
    let data = tempfile::TempDir::new().expect("isolated restart data root");
    audit_export_runtime::ensure_directory(data.path()).unwrap();
    let exporter = data.path().join("audit_export");
    audit_export_runtime::ensure_directory(&exporter).unwrap();
    let trust = exporter.join("ca.pem");
    private_write(&trust, &ca);
    let config = Config {
        enabled: true,
        endpoint: format!("https://localhost:{}", relay.port),
        database: fresh_database_name("server_restart"),
        token_path: exporter.join("immudb.token").display().to_string(),
        state_path: exporter.join("last_state.bin").display().to_string(),
        trust_store_path: trust.display().to_string(),
        server_pubkey_fingerprint: tls_pin,
        state_signing_pubkey_fingerprint: state_pin,
        batch_size: 16,
        batch_interval_ms: 100,
        backoff_initial_ms: 100,
        backoff_cap_ms: 1000,
        include_actions: vec!["auth_login".into()],
        ..Config::default()
    };
    config.validate().expect("valid real exporter config");
    let authority = format!("localhost:{}", relay.port);
    let connect =
        || connect_immudb(&config).map(|stream| TlsGrpcTransport::new(stream, authority.clone()));
    let mut transport = connect().expect("pinned native TLS restart fixture");
    let old_token = fixture_login(&mut transport);
    let old_token = create_fresh_database(&mut transport, &old_token, &config.database);
    drop(transport);
    private_write(Path::new(&config.token_path), old_token.as_bytes());
    private_write(
        &exporter.join("immudb.toml"),
        config.to_toml_string().as_bytes(),
    );

    let mut runtime = audit_export_runtime::start_configured_at(data.path())
        .unwrap()
        .unwrap();
    let mut emitted = 0;
    let emit = |runtime: &mut _, emitted: &mut usize| {
        emit_login(runtime, &format!("restart-{emitted:05}"));
        *emitted += 1;
        std::thread::sleep(Duration::from_millis(5));
    };
    wait_status(&mut runtime, |s| s.contains("last_result=running"));
    for _ in 0..PHASE {
        emit(&mut runtime, &mut emitted);
    }
    wait_status(&mut runtime, |s| s.contains("success tx="));

    // Stop the server while records keep coming.
    let stopper = {
        let name = server.name.clone();
        std::thread::spawn(move || docker(&["stop", "--time", "10"], &name))
    };
    while !stopper.is_finished() {
        emit(&mut runtime, &mut emitted);
    }
    stopper.join().expect("owned server stop");
    let emitted_at_stop = emitted;
    relay.upstream.store(0, Ordering::SeqCst);
    // The relay accepts and closes every connection, so each attempt fails
    // inside the TLS handshake.
    wait_status(&mut runtime, |s| s.contains("retry code=-5"));
    let anchor_at_stop = saved(&config, &signing_pin);
    let started = Instant::now();
    while relay.refused.load(Ordering::SeqCst) < 2 {
        assert!(
            started.elapsed() < WAIT_LIMIT,
            "exporter keeps reconnecting"
        );
        emit(&mut runtime, &mut emitted);
    }
    for _ in 0..PHASE {
        emit(&mut runtime, &mut emitted);
    }
    let current = status(&mut runtime);
    assert!(!current.contains("HALT"), "sanitized status: {current}");
    let refused = relay.refused.load(Ordering::SeqCst);

    docker(&["start"], &server.name);
    let port = server.port();
    let direct = Config {
        endpoint: format!("https://localhost:{port}"),
        ..config.clone()
    };
    let started = Instant::now();
    let mut transport = loop {
        match connect_immudb(&direct) {
            Ok(stream) => break TlsGrpcTransport::new(stream, format!("localhost:{port}")),
            Err(_) => assert!(started.elapsed() < WAIT_LIMIT, "restarted server readiness"),
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let old_token_status = |transport: &mut _| {
        let mut store = NoWrites;
        let database = config.database.clone();
        match ImmudbClient::new(transport, &mut store, old_token.clone(), database).current_state()
        {
            Err(ClientError::Grpc { status, .. }) => status,
            Err(_) => panic!("restarted server transport; client details withheld"),
            Ok(_) => 0,
        }
    };
    assert_eq!(old_token_status(&mut transport), 2, "login did not survive");

    // The exporter reaches the server again and halts on its dead login.
    relay.upstream.store(port, Ordering::SeqCst);
    let started = Instant::now();
    while !status(&mut runtime).contains("DecodeFailure") {
        assert!(started.elapsed() < WAIT_LIMIT, "halt on the dead login");
        emit(&mut runtime, &mut emitted);
    }
    // Longer than two token checks: the unchanged file causes no attempt.
    let attempts = || {
        let all = records(data.path());
        let exporter = all.iter().filter(|(_, row)| {
            matches!(
                action(row),
                "audit_export_attempt" | "audit_export_decode_failure"
            )
        });
        exporter.count()
    };
    let attempts_at_halt = attempts();
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(2500) {
        emit(&mut runtime, &mut emitted);
    }
    assert_eq!(attempts(), attempts_at_halt, "no retry with the old token");
    assert!(status(&mut runtime).contains("DecodeFailure"));
    assert_eq!(saved(&config, &signing_pin), anchor_at_stop);

    // The operator logs in again. From then on immudb answers the old token of
    // the same user with INTERNAL instead of UNKNOWN.
    let token = fixture_login(&mut transport);
    let token = select_database(&mut transport, &token, &config.database, true);
    assert_eq!(old_token_status(&mut transport), 13, "old token stays dead");

    // The only step on the box: a new token at the same path.
    let staged = exporter.join("immudb.token.new");
    private_write(&staged, token.as_bytes());
    fs::rename(&staged, &config.token_path).expect("atomic token replacement");
    let started = Instant::now();
    loop {
        let current = status(&mut runtime);
        if current.contains("success tx=") {
            break;
        }
        assert!(
            started.elapsed() < WAIT_LIMIT,
            "resume after the new token; sanitized status: {current}"
        );
        emit(&mut runtime, &mut emitted);
    }
    for _ in 0..PHASE {
        emit(&mut runtime, &mut emitted);
    }

    // Expected server entries, in local FIFO (ordinal) order.
    let host = host_id(data.path());
    let mut expected = BTreeMap::new();
    let mut last_key = Vec::new();
    let text = fs::read_to_string(data.path().join("audit/log.jsonl")).unwrap();
    for (ordinal, line) in (1..).zip(text[..=text.rfind('\n').unwrap()].lines()) {
        let object = json::decode(line.as_bytes()).unwrap();
        if action(&object) == "auth_login" {
            let (key, value) = expected_login(ordinal, host, line, &object);
            last_key.clone_from(&key);
            assert!(expected.insert(key, (expected.len(), value)).is_none());
        }
    }
    assert_eq!(expected.len(), emitted);

    let (last, last_alh, entries) = read_back_fifo(
        &mut transport,
        &token,
        &config,
        &signing_pin,
        &expected,
        &mut runtime,
    );
    drop(runtime);
    assert_eq!(saved(&config, &signing_pin), last);
    assert_eq!(last_alh, last.tx_hash);
    let mut store = NoWrites;
    let current = ImmudbClient::new(
        &mut transport,
        &mut store,
        token.clone(),
        config.database.clone(),
    )
    .current_state()
    .expect_sanitized("final signed state");
    assert_eq!(current.tx_id, last.tx_id, "no other transaction");
    let last_expected = &expected[&last_key].1;
    assert_eq!(
        &stored_value(&mut transport, &token, &last_key, last.tx_id),
        last_expected
    );

    let all = records(data.path());
    let count = |verb: &str, code: i64| {
        all.iter()
            .filter(|(_, row)| {
                action(row) == verb && row.get("code").and_then(Json::as_int) == Some(code)
            })
            .count()
    };
    let retries = count("audit_export_attempt", -5);
    assert!(retries >= 3, "the outage was retried: {retries}");
    assert!(
        all.iter()
            .filter(|(_, row)| action(row) == "audit_export_attempt")
            .all(|(_, row)| matches!(row.get("code").and_then(Json::as_int), Some(0 | -5 | -110))),
        "only lost connections were retried"
    );
    // One halt, on the dead login. No configuration change ended it.
    let halts: Vec<_> = all
        .iter()
        .filter(|(_, row)| action(row) == "audit_export_decode_failure")
        .map(|(_, row)| extra_u64(row, "grpc_status"))
        .collect();
    assert_eq!(halts, [2]);
    for verb in [
        "audit_export_overflow",
        "audit_export_proof_failure",
        "audit_export_rollback_suspected",
        "config_write",
    ] {
        assert!(all.iter().all(|(_, row)| action(row) != verb), "{verb}");
    }
    assert_eq!(count("audit_export_state_init", 0), 1, "one process");
    assert!(all
        .iter()
        .all(|(line, _)| !line.contains(&token) && !line.contains(&old_token)));
    println!(
        "SERVER_RESTART_VERIFIED database={} records={emitted} emitted_before_stop={emitted_at_stop} transactions={} redelivered_entries={} retries={retries} closed_handshakes={refused} dead_login_halts={}",
        config.database,
        last.tx_id,
        entries - emitted,
        halts.len()
    );
}

/// Fixture setup only: give the official auditor a nonempty authenticated
/// baseline before the separate production-lifecycle soak starts. Refuses to
/// alter an existing nonempty database and never prints response credentials.
#[test]
#[ignore = "explicitly provisioned fresh pinned local immudb TLS fixture only"]
fn prepare_soak_fixture() {
    let port = input("SMALLAIOS_AUDIT_E2E_PORT")
        .parse::<u16>()
        .expect("numeric loopback port");
    assert_ne!(port, 0);
    let signing_pin = digest(&input("SMALLAIOS_AUDIT_E2E_STATE_PIN"));
    let local = tempfile::TempDir::new().expect("private fixture setup state");
    audit_export_runtime::ensure_directory(local.path()).unwrap();
    let config = Config {
        enabled: true,
        endpoint: format!("https://localhost:{port}"),
        database: "smallaios_audit".into(),
        trust_store_path: input("SMALLAIOS_AUDIT_E2E_CA_PEM"),
        server_pubkey_fingerprint: input("SMALLAIOS_AUDIT_E2E_TLS_PIN"),
        state_signing_pubkey_fingerprint: input("SMALLAIOS_AUDIT_E2E_STATE_PIN"),
        state_path: local
            .path()
            .join("fixture-anchor.bin")
            .display()
            .to_string(),
        ..Config::default()
    };
    config.validate().unwrap();
    let stream = connect_immudb(&config).expect("pinned native TLS fixture preparation");
    let mut transport = TlsGrpcTransport::new(stream, format!("localhost:{port}"));
    let token = fixture_login(&mut transport);
    let token = fixture_database(&mut transport, &token);
    let mut store = audit_export_runtime::FilesystemStateStore::new(&config.state_path);
    let client = ImmudbClient::new(&mut transport, &mut store, token, config.database);
    let mut writer = VerifiedWriter::open(client, signing_pin)
        .expect_sanitized("authenticate empty fixture database");
    assert_eq!(
        writer.observed_tx_id(),
        0,
        "fixture preparation requires an empty database"
    );
    let state = writer
        .write(vec![KeyValue {
            key: b"fixture/official-audit-baseline".to_vec(),
            value: b"smallaios immutable fixture baseline v1".to_vec(),
            metadata: None,
        }])
        .expect_sanitized("write and persist verified fixture baseline");
    assert_eq!(state.tx_id, 1);
    println!("SOAK_BASELINE_READY database=smallaios_audit tx_id=1; authenticated setup only");
}

/// Exactly 10,000 original records paced over five real monotonic minutes.
/// This checks every committed key/value digest, not only the final state.
/// The fixture runner separately executes the pinned official immuclient audit.
#[test]
#[ignore = "five real minutes and explicitly provisioned pinned local immudb TLS fixture"]
fn production_soak_10000_records_over_five_minutes() {
    const RECORDS: usize = 10_000;
    const DURATION: Duration = Duration::from_secs(5 * 60);
    let port = input("SMALLAIOS_AUDIT_E2E_PORT")
        .parse::<u16>()
        .expect("numeric loopback port");
    assert_ne!(port, 0);
    let ca = fs::read(input("SMALLAIOS_AUDIT_E2E_CA_PEM")).expect("public fixture CA");
    let tls_pin = input("SMALLAIOS_AUDIT_E2E_TLS_PIN");
    let state_pin = input("SMALLAIOS_AUDIT_E2E_STATE_PIN");
    let _ = digest(&tls_pin);
    let signing_pin = digest(&state_pin);
    let data = tempfile::TempDir::new().expect("isolated soak data root");
    audit_export_runtime::ensure_directory(data.path()).unwrap();
    let exporter = data.path().join("audit_export");
    audit_export_runtime::ensure_directory(&exporter).unwrap();
    let trust = exporter.join("ca.pem");
    private_write(&trust, &ca);
    let config = Config {
        enabled: true,
        endpoint: format!("https://localhost:{port}"),
        database: "smallaios_audit".into(),
        token_path: exporter.join("immudb.token").display().to_string(),
        state_path: exporter.join("last_state.bin").display().to_string(),
        trust_store_path: trust.display().to_string(),
        server_pubkey_fingerprint: tls_pin,
        state_signing_pubkey_fingerprint: state_pin,
        batch_size: 100,
        batch_interval_ms: 1000,
        backoff_initial_ms: 100,
        backoff_cap_ms: 1000,
        include_actions: vec!["auth_login".into()],
        ..Config::default()
    };
    config.validate().unwrap();
    let stream = connect_immudb(&config).expect("pinned native TLS soak fixture");
    let mut transport = TlsGrpcTransport::new(stream, format!("localhost:{port}"));
    let token = fixture_login(&mut transport);
    let token = fixture_database(&mut transport, &token);
    private_write(Path::new(&config.token_path), token.as_bytes());
    private_write(
        &exporter.join("immudb.toml"),
        config.to_toml_string().as_bytes(),
    );
    let mut oracle_store = NoWrites;
    let mut oracle = ImmudbClient::new(
        &mut transport,
        &mut oracle_store,
        token.clone(),
        config.database.clone(),
    );
    let initial = oracle
        .current_state()
        .expect_sanitized("soak initial signed state");
    assert_eq!(initial.db, config.database);
    verify_signed_state(&initial, &signing_pin).expect("independent initial signing identity");
    let mut runtime = audit_export_runtime::start_configured_at(data.path())
        .unwrap()
        .unwrap();
    wait_status(&mut runtime, |s| {
        s.contains("last_result=ready") || s.contains("last_result=running")
    });
    let host = host_id(data.path());
    assert!(!Path::new(&config.state_path).exists());
    let started = Instant::now();
    let mut next_progress = 60;
    for index in 0..RECORDS {
        // Last record is injected no earlier than exactly five real minutes.
        let due = Duration::from_nanos(
            (DURATION.as_nanos() * (index + 1) as u128 / RECORDS as u128) as u64,
        );
        if let Some(delay) = due.checked_sub(started.elapsed()) {
            std::thread::sleep(delay);
        }
        emit_login(&mut runtime, &format!("soak-{index:05}"));
        if started.elapsed().as_secs() >= next_progress {
            let current = status(&mut runtime);
            assert!(
                !current.contains("HALT"),
                "sanitized soak status: {current}"
            );
            println!(
                "soak progress: {}/{} records, {} real seconds, {}",
                index + 1,
                RECORDS,
                started.elapsed().as_secs(),
                current.lines().last().unwrap_or("status missing")
            );
            next_progress += 60;
        }
    }
    assert!(started.elapsed() >= DURATION);

    // AuthLogin append has completed before returning, but a worker self-event
    // may currently be appended. Read only complete lines of this snapshot.
    let text = fs::read_to_string(data.path().join("audit/log.jsonl")).unwrap();
    let complete = &text[..=text.rfind('\n').expect("complete local records")];
    let mut expected = BTreeMap::new();
    let mut last_key = Vec::new();
    let mut originals = 0;
    for (index, line) in complete.lines().enumerate() {
        let object = json::decode(line.as_bytes()).unwrap();
        if action(&object) != "auth_login" {
            continue;
        }
        let who = object.get("who").and_then(Json::as_str).unwrap();
        assert!(
            who.contains(&format!(":soak-{originals:05}@tty/session:")),
            "ordered unique source records"
        );
        let (key, value) = expected_login((index + 1) as u64, host, line, &object);
        let mut encoded_key = vec![0];
        encoded_key.extend_from_slice(&key);
        let mut encoded_value = vec![0];
        encoded_value.extend_from_slice(&value);
        assert!(expected
            .insert(
                encoded_key.clone(),
                (sha256(&encoded_value), encoded_value.len())
            )
            .is_none());
        last_key = encoded_key;
        originals += 1;
    }
    assert_eq!(originals, RECORDS);

    // A signed committed transaction containing the final FIFO entry proves
    // the queue drained; the exhaustive set comparison below detects loss.
    let drain_started = Instant::now();
    let mut last_checked = 0;
    let final_state = loop {
        let candidate = saved(&config, &signing_pin);
        if candidate.tx_id != last_checked {
            last_checked = candidate.tx_id;
            let response = oracle
                .verifiable_tx_by_id(candidate.tx_id, candidate.tx_id)
                .expect_sanitized("soak drain transaction");
            let tx = response.tx.as_ref().unwrap();
            assert_eq!(verify_tx(tx).unwrap().as_slice(), candidate.tx_hash);
            if tx.entries.iter().any(|entry| entry.key == last_key) {
                break candidate;
            }
        }
        assert!(
            drain_started.elapsed() < WAIT_LIMIT,
            "soak final entry did not persist"
        );
        let current = status(&mut runtime);
        assert!(
            !current.contains("HALT"),
            "sanitized soak status: {current}"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    drop(runtime);
    assert_eq!(saved(&config, &signing_pin), final_state);
    let all = records(data.path());
    assert_eq!(
        all.iter()
            .filter(|(_, row)| action(row) == "auth_login")
            .count(),
        RECORDS
    );
    assert!(all.iter().all(|(_, row)| ![
        "audit_export_overflow",
        "audit_export_proof_failure",
        "audit_export_rollback_suspected",
        "audit_export_decode_failure",
    ]
    .contains(&action(row))));
    assert!(all.iter().all(|(line, _)| !line.contains(&token)));
    let mut verified_entries = 0;
    let mut previous_alh = initial.tx_hash.clone();
    for tx_id in initial.tx_id + 1..=final_state.tx_id {
        let response = oracle
            .verifiable_tx_by_id(tx_id, tx_id)
            .expect_sanitized("read every soak transaction");
        let tx = response.tx.as_ref().unwrap();
        let header = tx.header.as_ref().unwrap();
        assert_eq!(header.id, tx_id);
        assert_eq!(
            header.prev_alh, previous_alh,
            "complete read-back ALH chain"
        );
        let alh = verify_tx(tx).expect("soak transaction Eh and ALH");
        previous_alh = alh.to_vec();
        verify_signed_state(
            &ImmutableState {
                db: config.database.clone(),
                tx_id,
                tx_hash: alh.to_vec(),
                signature: response.signature,
            },
            &signing_pin,
        )
        .expect("independent signature for every soak transaction");
        oracle
            .verify_consistency(
                response.dual_proof.as_ref().unwrap(),
                tx_id,
                tx_id,
                &alh,
                &alh,
            )
            .expect_sanitized("soak transaction identity proof");
        for entry in &tx.entries {
            let (value_hash, value_len) = expected
                .remove(&entry.key)
                .expect("exactly one requested key, no unrelated write");
            assert_eq!(entry.h_value, value_hash);
            assert_eq!(entry.v_len as usize, value_len);
            verified_entries += 1;
        }
    }
    assert_eq!(
        previous_alh, final_state.tx_hash,
        "read-back chain reaches saved authenticated anchor"
    );
    assert_eq!(verified_entries, RECORDS);
    assert!(
        expected.is_empty(),
        "all requested records committed exactly once in this fault-free run"
    );
    let batches = (final_state.tx_id - initial.tx_id) as usize;
    assert_self_events(data.path(), &final_state, batches);
    let mut runtime = audit_export_runtime::start_configured_at(data.path())
        .unwrap()
        .unwrap();
    wait_status(&mut runtime, |s| {
        s.contains("last_result=ready") || s.contains("last_result=running")
    });
    drop(runtime); // real full-chain replay and trusted-state resume
    assert_eq!(host_id(data.path()), host);
    assert_eq!(saved(&config, &signing_pin), final_state);
    println!("SOAK_VERIFIED database=smallaios_audit records={verified_entries} batches={batches} elapsed_seconds={} final_tx_id={}",
        started.elapsed().as_secs(), final_state.tx_id);
    println!("Pinned immuclient audit is a separate required fixture-runner step, not inferred from this Rust result.");
}

/// Explicitly authorized defensive test, never run against an existing fixture.
/// The separate runner creates the only eligible container and private data root.
#[test]
#[ignore = "requires new disposable owned fixture; deliberately changes one backed-up AHT bit"]
fn production_detects_disposable_tree_tamper() {
    let fixture = DisposableFixture::from_runner();
    let port = fixture.port();
    let data = fixture.root.join("client");
    assert!(!data.exists(), "a new test client is mandatory");
    audit_export_runtime::ensure_directory(&data).unwrap();
    let exporter = data.join("audit_export");
    audit_export_runtime::ensure_directory(&exporter).unwrap();
    let signing_pin = digest(&input("SMALLAIOS_AUDIT_E2E_STATE_PIN"));
    let mut config = Config {
        enabled: true,
        endpoint: format!("https://localhost:{port}"),
        database: "defaultdb".into(),
        token_path: exporter.join("immudb.token").display().to_string(),
        state_path: exporter.join("last_state.bin").display().to_string(),
        trust_store_path: input("SMALLAIOS_AUDIT_E2E_CA_PEM"),
        server_pubkey_fingerprint: input("SMALLAIOS_AUDIT_E2E_TLS_PIN"),
        state_signing_pubkey_fingerprint: input("SMALLAIOS_AUDIT_E2E_STATE_PIN"),
        batch_size: 1,
        batch_interval_ms: 100,
        backoff_initial_ms: 100,
        backoff_cap_ms: 1000,
        buffer_bytes: 1024 * 1024,
        include_actions: vec!["auth_login".into()],
        ..Config::default()
    };
    config.validate().unwrap();
    let stream = connect_immudb(&config).expect("native TLS to new disposable fixture");
    let mut transport = TlsGrpcTransport::new(stream, format!("localhost:{port}"));
    let token = fixture_login(&mut transport);
    let mut no_writes = NoWrites;
    let initial = ImmudbClient::new(
        &mut transport,
        &mut no_writes,
        token.clone(),
        config.database.clone(),
    )
    .current_state()
    .expect_sanitized("authenticate empty disposable fixture");
    verify_signed_state(&initial, &signing_pin).unwrap();
    assert_eq!(initial.tx_id, 0, "refuse any previously used database");
    private_write(Path::new(&config.token_path), token.as_bytes());
    private_write(
        &exporter.join("immudb.toml"),
        config.to_toml_string().as_bytes(),
    );

    // These two transactions are real production Ring -> tap -> worker writes.
    let mut runtime = audit_export_runtime::start_configured_at(&data)
        .unwrap()
        .unwrap();
    wait_status(&mut runtime, |s| {
        s.contains("last_result=ready") || s.contains("last_result=running")
    });
    emit_login(&mut runtime, "tamper-first");
    wait_status(&mut runtime, |s| successful_tx(s) == Some(1));
    let first = saved(&config, &signing_pin);
    emit_login(&mut runtime, "tamper-second");
    wait_status(&mut runtime, |s| successful_tx(s) == Some(2));
    let anchor = saved(&config, &signing_pin);
    assert_self_events(&data, &anchor, 2);
    drop(runtime);
    let saved_before = fs::read(&config.state_path).unwrap();
    private_write(&fixture.root.join("local-state.before.bin"), &saved_before);

    // One other fixture writer creates a real forward history for boot checking,
    // without advancing the production client's persisted tx2 anchor.
    let mut seed_store =
        audit_export_runtime::FilesystemStateStore::new(fixture.root.join("fixture-writer.bin"));
    let client = ImmudbClient::new(
        &mut transport,
        &mut seed_store,
        token.clone(),
        config.database.clone(),
    );
    let mut writer =
        VerifiedWriter::open(client, signing_pin).expect_sanitized("fixture-only writer boot");
    let target = writer
        .write(vec![KeyValue {
            key: b"fixture/forward-history".to_vec(),
            value: b"one known transaction outside production saved anchor".to_vec(),
            metadata: None,
        }])
        .expect_sanitized("verified fixture-only forward transaction");
    assert_eq!(target.tx_id, 3);
    drop(writer);
    let mut oracle = ImmudbClient::new(
        &mut transport,
        &mut no_writes,
        token,
        config.database.clone(),
    );
    let honest = oracle
        .verifiable_tx_by_id(3, 2)
        .expect_sanitized("honest forward proof control");
    let proof = honest.dual_proof.as_ref().unwrap();
    assert_eq!(proof.source_tx_header.as_ref().unwrap().bl_tx_id, 1);
    assert_eq!(proof.target_tx_header.as_ref().unwrap().bl_tx_id, 2);
    let alhs: [[u8; 32]; 3] = [
        first.tx_hash.as_slice().try_into().unwrap(),
        anchor.tx_hash.as_slice().try_into().unwrap(),
        target.tx_hash.as_slice().try_into().unwrap(),
    ];
    oracle
        .verify_consistency(proof, 2, 3, &alhs[1], &alhs[2])
        .expect_sanitized("honest signed history must verify before mutation");
    assert_eq!(
        proof.consistency_proof,
        vec![
            merkle_leaf(&alhs[0]).to_vec(),
            merkle_leaf(&alhs[1]).to_vec()
        ]
    );
    assert_eq!(
        proof.last_inclusion_proof,
        vec![merkle_leaf(&alhs[0]).to_vec()]
    );
    drop(oracle);
    drop(transport);

    fixture.stop();
    let changed_leaf = mutate_owned_first_tree_leaf(&fixture, &alhs);
    fixture.docker(&["start"]);
    let port = fixture.port(); // Docker may choose a new loopback port on restart.
    config.endpoint = format!("https://localhost:{port}");
    let started = Instant::now();
    let stream = loop {
        if let Ok(stream) = connect_immudb(&config) {
            break stream;
        }
        assert!(
            started.elapsed() < WAIT_LIMIT,
            "disposable fixture restart timeout"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut transport = TlsGrpcTransport::new(stream, format!("localhost:{port}"));
    let token = fixture_login(&mut transport);
    // Only isolated test files are refreshed while Management is stopped.
    fs::write(&config.token_path, token.as_bytes()).unwrap();
    fs::write(exporter.join("immudb.toml"), config.to_toml_string()).unwrap();
    let mut oracle = ImmudbClient::new(
        &mut transport,
        &mut no_writes,
        token,
        config.database.clone(),
    );
    let current = oracle
        .current_state()
        .expect_sanitized("signed state after tree-only change");
    verify_signed_state(&current, &signing_pin).unwrap();
    assert_eq!(current.tx_id, target.tx_id);
    assert_eq!(current.tx_hash, target.tx_hash);
    let changed = oracle
        .verifiable_tx_by_id(3, 2)
        .expect_sanitized("server must return a proof, not a storage error");
    assert_eq!(
        changed.tx, honest.tx,
        "transaction contents and committed header are unchanged"
    );
    assert_eq!(verify_tx(changed.tx.as_ref().unwrap()).unwrap(), alhs[2]);
    verify_signed_state(
        &ImmutableState {
            db: config.database.clone(),
            tx_id: 3,
            tx_hash: alhs[2].to_vec(),
            signature: changed.signature.clone(),
        },
        &signing_pin,
    )
    .unwrap();
    let mut expected = honest.dual_proof.unwrap();
    expected.consistency_proof[0] = changed_leaf.to_vec();
    expected.last_inclusion_proof[0] = changed_leaf.to_vec();
    assert_eq!(
        changed.dual_proof.as_ref(),
        Some(&expected),
        "only the selected persisted node enters the two proof terms"
    );
    let error = oracle.verify_consistency(
        changed.dual_proof.as_ref().unwrap(),
        2,
        3,
        &alhs[1],
        &alhs[2],
    );
    assert!(
        matches!(
            error,
            Err(ClientError::VerificationAt {
                stage: VerificationStage::Consistency,
                error: VerifyError::Mismatch,
            })
        ),
        "the controlled tree change must be a consistency mismatch"
    );

    // The real lifecycle now performs the same authenticated startup check.
    let mut runtime = audit_export_runtime::start_configured_at(&data)
        .unwrap()
        .unwrap();
    let started = Instant::now();
    loop {
        let observed = status(&mut runtime);
        if observed.contains("HALT: bootstrap verification") {
            break;
        }
        assert!(
            started.elapsed() < WAIT_LIMIT,
            "expected proof halt; sanitized status: {observed}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    emit_login(&mut runtime, "tamper-must-stay-local");
    std::thread::sleep(Duration::from_millis(1200)); // Beyond the configured retry cap.
    assert!(status(&mut runtime).contains("HALT: bootstrap verification; ProofFailure"));
    drop(runtime);
    assert_eq!(fs::read(&config.state_path).unwrap(), saved_before);
    assert_eq!(saved(&config, &signing_pin), anchor);
    let all = records(&data);
    let failures: Vec<_> = all
        .iter()
        .filter(|(_, record)| action(record) == "audit_export_proof_failure")
        .collect();
    assert_eq!(failures.len(), 1, "exactly one durable local proof failure");
    assert_eq!(failures[0].1.get("code").and_then(Json::as_int), Some(-74));
    assert_eq!(
        failures[0]
            .1
            .get("extra")
            .unwrap()
            .get("failure_reason")
            .and_then(Json::as_str),
        Some("consistency")
    );
    assert_eq!(
        all.iter()
            .filter(|(_, record)| action(record) == "immudb_state")
            .count(),
        2
    );
    assert_eq!(
        all.iter()
            .filter(|(_, record)| action(record) == "audit_export_attempt")
            .count(),
        2
    );
    assert!(all.iter().all(|(_, record)| ![
        "audit_export_decode_failure",
        "audit_export_rollback_suspected"
    ]
    .contains(&action(record))));
    for pair in all.windows(2) {
        assert_eq!(pair[1].1.get("prev_hash"), pair[0].1.get("hash"));
    }
    let after = oracle
        .current_state()
        .expect_sanitized("halted exporter must not write");
    verify_signed_state(&after, &signing_pin).unwrap();
    assert_eq!(after.tx_id, 3);
    assert_eq!(after.tx_hash, target.tx_hash);
    fixture.stop();
    println!("TAMPER_VERIFIED source_tx_id=2 target_tx_id=3 changed_bits=1 failure_reason=consistency code=-74 saved_state_unchanged=true server_proof_received=true");
}
