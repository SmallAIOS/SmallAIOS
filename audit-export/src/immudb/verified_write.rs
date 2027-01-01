// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Authenticated write-to-durable-state transaction boundary.
//!
//! Protocol facts were checked at immudb v1.11.0 commit
//! `f07d3ac01c068e3d6e760afaaf1f1db20b36d0bc`: `pkg/database/meta.go`
//! defines the plain key/value domains, `pkg/database/database.go` selects
//! write/proof endpoints, and `pkg/server/db_operations.go` signs the dual
//! proof's target header. This is an independent Rust implementation, not
//! upstream implementation code.

use super::client::{ClientError, ImmudbClient, VerificationStage};
use super::schema::{ImmutableState, KeyValue, Signature, Tx, TxEntry, VerifiableTx};
use super::state::{PersistedState, StateStore};
use super::transport::GrpcTransport;
use super::verify::{
    entry_digest, merkle_branch, merkle_leaf, recompute_alh, verify_inclusion, verify_signed_state,
    verify_tx, VerifyError,
};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use smallaios_security::sha2::Sha256;

type Digest = [u8; 32];

/// One serialized exporter writer with an authenticated durable anchor.
///
/// Constructing it performs startup verification but never saves CurrentState
/// or replaces the last acknowledged write. A successful [`Self::write`]
/// returns only after StateStore::save succeeds. On any error the in-memory
/// anchor stays unchanged. Keep this object across retryable failures,
/// especially an uncertain filesystem save that failed after rename; do not
/// reload an unacknowledged state and silently change the retry's proveSince.
/// A separate freshness floor tracks the authenticated startup head and each
/// fully verified write reply, even when its save fails. A later write RPC
/// must return a newer transaction; a prior matching reply cannot be replayed.
/// Transport reconnection belongs inside the supplied transport adapter.
/// After a transport failure the next write first repeats the startup
/// authentication of the saved anchor: the adapter then talks to a new
/// connection, possibly to a restarted, restored or fallback server, and the
/// failed write may or may not have committed there.
/// Exclusive ownership of the state file is required for this lifetime.
pub struct VerifiedWriter<'a, T: GrpcTransport, S: StateStore> {
    client: ImmudbClient<'a, T, S>,
    signing_pin: Digest,
    anchor: Option<PersistedState>,
    // Freshness is distinct from durability: even an authenticated write
    // whose save fails must not be replayed as the result of a later RPC.
    observed_tx_id: u64,
    // Set by a transport failure, cleared by a repeated authentication.
    reauthenticate: bool,
}

impl<'a, T: GrpcTransport, S: StateStore> VerifiedWriter<'a, T, S> {
    /// Authenticate disk and server startup state, including forward history.
    /// The signing pin must come from independently authenticated config,
    /// never from the server's reply or its TLS certificate.
    pub fn open(
        mut client: ImmudbClient<'a, T, S>,
        signing_pin: Digest,
    ) -> Result<Self, ClientError> {
        verify_saved_anchor(None, client.database(), &signing_pin)?;
        let anchor = client.load_saved_state()?;
        verify_saved_anchor(anchor.as_ref(), client.database(), &signing_pin)?;
        let observed_tx_id = authenticate_head(&mut client, anchor.as_ref(), &signing_pin)?;
        Ok(Self {
            client,
            signing_pin,
            anchor,
            observed_tx_id,
            reauthenticate: false,
        })
    }

    /// Last authenticated, successfully saved write; unchanged by boot reads
    /// or failed writes. This is not the latest unrelated server transaction.
    pub fn state(&self) -> Option<&PersistedState> {
        self.anchor.as_ref()
    }

    /// Authenticated freshness floor, distinct from the durable write anchor.
    /// Starts at the verified startup CurrentState and advances after every
    /// fully verified write reply, even if saving that reply's state fails.
    /// Replacing this writer must not silently lower this floor or substitute
    /// an unacknowledged on-disk state for its retained saved anchor.
    pub fn observed_tx_id(&self) -> u64 {
        self.observed_tx_id
    }

    /// Send and authenticate one exact batch, then durably save its state.
    ///
    /// Plain nonempty unique keys and empty metadata are supported. Returned
    /// transaction order need not equal request order; its authenticated order
    /// is used for Merkle paths. Extra, missing, duplicate or substituted
    /// entries are rejected. No separate CurrentState call races this write;
    /// only a write that follows a transport failure authenticates the
    /// server's head first, before it sends any record.
    pub fn write(&mut self, kvs: Vec<KeyValue>) -> Result<PersistedState, ClientError> {
        let expected = prepare_entries(&kvs).map_err(inclusion)?;
        let result = self.write_prepared(kvs, expected);
        if matches!(result, Err(ClientError::Transport(_))) {
            self.reauthenticate = true;
        }
        result
    }

    fn write_prepared(
        &mut self,
        kvs: Vec<KeyValue>,
        expected: BTreeMap<Vec<u8>, TxEntry>,
    ) -> Result<PersistedState, ClientError> {
        if self.reauthenticate {
            let head =
                authenticate_head(&mut self.client, self.anchor.as_ref(), &self.signing_pin)?;
            if head < self.observed_tx_id {
                return Err(ClientError::RollbackSuspected {
                    local_tx_id: self.observed_tx_id,
                    remote_tx_id: head,
                });
            }
            self.observed_tx_id = head;
            self.reauthenticate = false;
        }
        let since = self.anchor.as_ref().map_or(0, |state| state.tx_id);
        let response = self.client.verifiable_set(kvs, since)?;
        let tx = response
            .tx
            .as_ref()
            .ok_or_else(|| inclusion(VerifyError::MissingField))?;
        verify_requested_entries(tx, expected).map_err(inclusion)?;
        let state = authenticate_response(&response, self.client.database(), &self.signing_pin)?;
        if state.tx_id <= self.observed_tx_id {
            return Err(consistency(VerifyError::Mismatch));
        }
        let alh = digest(&state.tx_hash).map_err(consistency)?;
        let (source_id, source_alh) = match &self.anchor {
            Some(saved) => (saved.tx_id, digest(&saved.tx_hash).map_err(consistency)?),
            // The pinned server returns an identity proof at the new write
            // for proveSince=0. Authenticate every supplied section anyway.
            None => (state.tx_id, alh),
        };
        self.client.verify_consistency(
            response
                .dual_proof
                .as_ref()
                .ok_or_else(|| consistency(VerifyError::MissingField))?,
            source_id,
            state.tx_id,
            &source_alh,
            &alh,
        )?;
        let saved = persistable(state).map_err(signature)?;
        self.observed_tx_id = saved.tx_id;
        self.client.persist_state(&saved)?;
        self.anchor = Some(saved.clone());
        Ok(saved)
    }
}

/// Fetch the server's signed head and authenticate it as an extension of
/// `anchor`. Returns the head's transaction ID; saves nothing.
fn authenticate_head<T: GrpcTransport, S: StateStore>(
    client: &mut ImmudbClient<'_, T, S>,
    anchor: Option<&PersistedState>,
    signing_pin: &Digest,
) -> Result<u64, ClientError> {
    let current = client.current_state()?;
    authenticate_state(&current, client.database(), signing_pin)?;
    let Some(saved) = anchor else {
        return Ok(current.tx_id);
    };
    if current.tx_id < saved.tx_id {
        return Err(ClientError::RollbackSuspected {
            local_tx_id: saved.tx_id,
            remote_tx_id: current.tx_id,
        });
    }
    if current.tx_id == saved.tx_id {
        if current.tx_hash != saved.tx_hash {
            return Err(consistency(VerifyError::Mismatch));
        }
        return Ok(current.tx_id);
    }
    let historical = client.verifiable_tx_by_id(current.tx_id, saved.tx_id)?;
    let target = authenticate_response(&historical, client.database(), signing_pin)?;
    if target.tx_id != current.tx_id || target.tx_hash != current.tx_hash {
        return Err(consistency(VerifyError::Mismatch));
    }
    client.verify_consistency(
        historical
            .dual_proof
            .as_ref()
            .ok_or_else(|| consistency(VerifyError::MissingField))?,
        saved.tx_id,
        current.tx_id,
        &digest(&saved.tx_hash).map_err(consistency)?,
        &digest(&current.tx_hash).map_err(consistency)?,
    )?;
    Ok(current.tx_id)
}

/// Authenticate an already-loaded local write anchor without network or file
/// access. Absence is a cold start, not a trusted server observation. This is
/// shared by startup preflight and VerifiedWriter::open; neither may accept a
/// saved zero transaction, wrong database or unverifiable signing identity.
pub fn verify_saved_anchor(
    state: Option<&PersistedState>,
    database: &str,
    signing_pin: &[u8; 32],
) -> Result<(), ClientError> {
    if database.is_empty() {
        return Err(signature(VerifyError::Malformed));
    }
    if let Some(saved) = state {
        // This file represents a successful write, not an empty database
        // observation. A real transaction always has a positive ID.
        if saved.tx_id == 0 {
            return Err(signature(VerifyError::Malformed));
        }
        authenticate_state(&saved_state(saved), database, signing_pin)?;
    }
    Ok(())
}

fn signature(error: VerifyError) -> ClientError {
    ClientError::VerificationAt {
        stage: VerificationStage::Signature,
        error,
    }
}

fn inclusion(error: VerifyError) -> ClientError {
    ClientError::VerificationAt {
        stage: VerificationStage::Inclusion,
        error,
    }
}

fn consistency(error: VerifyError) -> ClientError {
    ClientError::VerificationAt {
        stage: VerificationStage::Consistency,
        error,
    }
}

fn digest(bytes: &[u8]) -> Result<Digest, VerifyError> {
    bytes.try_into().map_err(|_| VerifyError::Malformed)
}

fn saved_state(saved: &PersistedState) -> ImmutableState {
    ImmutableState {
        db: saved.db.clone(),
        tx_id: saved.tx_id,
        tx_hash: saved.tx_hash.clone(),
        signature: Some(Signature {
            public_key: saved.public_key.clone(),
            signature: saved.signature.clone(),
        }),
    }
}

fn authenticate_state(
    state: &ImmutableState,
    database: &str,
    pin: &Digest,
) -> Result<(), ClientError> {
    if state.db != database {
        return Err(signature(VerifyError::Mismatch));
    }
    verify_signed_state(state, pin).map_err(signature)
}

fn authenticate_response(
    response: &VerifiableTx,
    database: &str,
    pin: &Digest,
) -> Result<ImmutableState, ClientError> {
    let tx = response
        .tx
        .as_ref()
        .ok_or_else(|| inclusion(VerifyError::MissingField))?;
    let header = tx
        .header
        .as_ref()
        .ok_or_else(|| inclusion(VerifyError::MissingField))?;
    let alh = verify_tx(tx).map_err(inclusion)?;
    let target = response
        .dual_proof
        .as_ref()
        .ok_or_else(|| consistency(VerifyError::MissingField))?
        .target_tx_header
        .as_ref()
        .ok_or_else(|| consistency(VerifyError::MissingField))?;
    if target.id != header.id || recompute_alh(target).map_err(consistency)? != alh {
        return Err(consistency(VerifyError::Mismatch));
    }
    let state = ImmutableState {
        db: database.into(),
        tx_id: header.id,
        tx_hash: alh.to_vec(),
        signature: response.signature.clone(),
    };
    authenticate_state(&state, database, pin)?;
    Ok(state)
}

fn persistable(state: ImmutableState) -> Result<PersistedState, VerifyError> {
    let signature = state.signature.ok_or(VerifyError::MissingField)?;
    Ok(PersistedState {
        db: state.db,
        tx_id: state.tx_id,
        tx_hash: state.tx_hash,
        public_key: signature.public_key,
        signature: signature.signature,
    })
}

fn prepare_entries(kvs: &[KeyValue]) -> Result<BTreeMap<Vec<u8>, TxEntry>, VerifyError> {
    if kvs.is_empty() || kvs.len() > i32::MAX as usize {
        return Err(VerifyError::Malformed);
    }
    let mut entries = BTreeMap::new();
    for kv in kvs {
        if kv.key.is_empty()
            || kv.key.len() >= u16::MAX as usize
            || kv.value.len() >= i32::MAX as usize
        {
            return Err(VerifyError::Malformed);
        }
        if kv
            .metadata
            .as_ref()
            .is_some_and(|m| m.deleted || m.non_indexable || m.unsupported_fields)
        {
            return Err(VerifyError::UnsupportedMetadata);
        }
        let mut key = Vec::with_capacity(kv.key.len() + 1);
        key.push(0); // SetKeyPrefix, pinned database/meta.go.
        key.extend_from_slice(&kv.key);
        let mut value = Sha256::new();
        value.update(&[0]); // PlainValuePrefix, not a reference value.
        value.update(&kv.value);
        let entry = TxEntry {
            key: key.clone(),
            h_value: value.finalize().to_vec(),
            v_len: (kv.value.len() + 1) as i32,
            metadata: None,
            value: Vec::new(),
        };
        if entries.insert(key, entry).is_some() {
            return Err(VerifyError::Malformed);
        }
    }
    Ok(entries)
}

fn verify_requested_entries(
    tx: &Tx,
    mut expected: BTreeMap<Vec<u8>, TxEntry>,
) -> Result<(), VerifyError> {
    let header = tx.header.as_ref().ok_or(VerifyError::MissingField)?;
    if expected.len() != tx.entries.len() {
        return Err(VerifyError::Mismatch);
    }
    // Compute all levels once. An odd final node is promoted unchanged.
    let mut levels = alloc::vec![tx
        .entries
        .iter()
        .map(|entry| entry_digest(entry, header.version).map(|value| merkle_leaf(&value)))
        .collect::<Result<Vec<_>, _>>()?];
    while levels.last().is_some_and(|nodes| nodes.len() > 1) {
        let next = levels
            .last()
            .ok_or(VerifyError::Malformed)?
            .chunks(2)
            .map(|pair| {
                if pair.len() == 2 {
                    merkle_branch(&pair[0], &pair[1])
                } else {
                    pair[0]
                }
            })
            .collect();
        levels.push(next);
    }
    let root = digest(&header.e_h)?;
    for (position, actual) in tx.entries.iter().enumerate() {
        let requested = expected.remove(&actual.key).ok_or(VerifyError::Mismatch)?;
        if actual.v_len != requested.v_len {
            return Err(VerifyError::Mismatch);
        }
        let mut index = position;
        let mut terms = Vec::new();
        for level in &levels[..levels.len() - 1] {
            if let Some(sibling) = level.get(index ^ 1) {
                terms.push(sibling.to_vec());
            }
            index /= 2;
        }
        verify_inclusion(
            &merkle_leaf(&entry_digest(&requested, header.version)?),
            position as u64,
            tx.entries.len() as u64,
            &terms,
            &root,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::immudb::client::method;
    use crate::immudb::schema::{KVMetadata, TxHeader};
    use crate::immudb::state::StateStoreError;
    use crate::immudb::transport::{Header, TransportError, UnaryResponse};
    use crate::immudb::wire::{decode_key, decode_len_delim, decode_varint, skip_field, WireType};
    use alloc::{format, string::String, vec};
    use std::collections::VecDeque;
    use std::path::PathBuf;

    const WIDTHS: [usize; 28] = [
        1, 2, 3, 4, 5, 7, 8, 9, 15, 16, 17, 31, 32, 33, 63, 64, 65, 127, 128, 129, 255, 256, 257,
        511, 512, 513, 1023, 1024,
    ];

    fn load(directory: &str, name: &str) -> Vec<u8> {
        std::fs::read(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join(directory)
                .join(name),
        )
        .unwrap()
    }

    fn tx_bytes(width: usize) -> Vec<u8> {
        load("proof_vectors", &format!("tx_w{width:04}.pb"))
    }

    fn state_bytes(width: usize) -> Vec<u8> {
        load("proof_vectors", &format!("state_v1_w{width:04}.bin"))
    }

    fn pin() -> Digest {
        let hex = include_str!("../../tests/proof_vectors/PROVENANCE.txt")
            .lines()
            .find_map(|line| line.strip_prefix("state-signing key SHA-256 (uncompressed SEC1): "))
            .unwrap();
        let mut bytes = [0; 32];
        for (index, value) in bytes.iter_mut().enumerate() {
            *value = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).unwrap();
        }
        bytes
    }

    fn saved(width: usize) -> PersistedState {
        persistable(ImmutableState::decode(&state_bytes(width)).unwrap()).unwrap()
    }

    fn kvs(width: usize) -> Vec<KeyValue> {
        (0..width)
            .map(|index| KeyValue {
                key: format!("w{width:04}-{index:04}").into_bytes(),
                value: format!("v{index:04}").into_bytes(),
                metadata: None,
            })
            .collect()
    }

    #[derive(Default)]
    struct Store {
        state: Option<PersistedState>,
        saves: usize,
        fail_after_replace: bool,
    }

    impl StateStore for Store {
        fn load(&self) -> Result<Option<PersistedState>, StateStoreError> {
            Ok(self.state.clone())
        }
        fn save(&mut self, state: &PersistedState) -> Result<(), StateStoreError> {
            self.saves += 1;
            self.state = Some(state.clone());
            if self.fail_after_replace {
                Err(StateStoreError::Io)
            } else {
                Ok(())
            }
        }
    }

    #[derive(Default)]
    struct Transport {
        replies: VecDeque<Result<Vec<u8>, TransportError>>,
        calls: Vec<(String, Vec<u8>)>,
    }

    impl Transport {
        fn new(replies: Vec<Vec<u8>>) -> Self {
            Self {
                replies: replies.into_iter().map(Ok).collect(),
                calls: Vec::new(),
            }
        }
    }

    impl GrpcTransport for Transport {
        fn unary_call(
            &mut self,
            method: &str,
            _: &[Header],
            body: &[u8],
        ) -> Result<UnaryResponse, TransportError> {
            self.calls.push((method.into(), body.to_vec()));
            let raw = self.replies.pop_front().expect("unexpected extra RPC")?;
            let mut frame = vec![0];
            frame.extend_from_slice(&(raw.len() as u32).to_be_bytes());
            frame.extend(raw);
            Ok(UnaryResponse {
                initial_headers: vec![Header::new(":status", "200")],
                body: frame,
                trailers: vec![Header::new("grpc-status", "0")],
            })
        }
    }

    fn client<'a>(
        transport: &'a mut Transport,
        store: &'a mut Store,
    ) -> ImmudbClient<'a, Transport, Store> {
        ImmudbClient::new(transport, store, "test-token".into(), "defaultdb".into())
    }

    fn field(bytes: &[u8], wanted: u32) -> Vec<u8> {
        let mut cursor = 0;
        while cursor < bytes.len() {
            let (tag, kind) = decode_key(bytes, &mut cursor).unwrap();
            if tag == wanted && kind == WireType::Len {
                return decode_len_delim(bytes, &mut cursor, bytes.len())
                    .unwrap()
                    .to_vec();
            }
            skip_field(bytes, &mut cursor, kind).unwrap();
        }
        panic!("missing test field {wanted}");
    }

    fn number(bytes: &[u8], wanted: u32) -> u64 {
        let mut cursor = 0;
        while cursor < bytes.len() {
            let (tag, kind) = decode_key(bytes, &mut cursor).unwrap();
            if tag == wanted && kind == WireType::Varint {
                return decode_varint(bytes, &mut cursor).unwrap();
            }
            skip_field(bytes, &mut cursor, kind).unwrap();
        }
        0
    }

    // Minimal independent reverse codec for derived fault injections. Original
    // successful bodies remain byte-for-byte captures from the live server.
    fn varint(mut n: u64, out: &mut Vec<u8>) {
        while n > 127 {
            out.push((n as u8 & 127) | 128);
            n >>= 7;
        }
        out.push(n as u8);
    }
    fn put_number(tag: u8, n: u64, out: &mut Vec<u8>) {
        out.push(tag << 3);
        varint(n, out);
    }
    fn put_bytes(tag: u8, bytes: &[u8], out: &mut Vec<u8>) {
        out.push((tag << 3) | 2);
        varint(bytes.len() as u64, out);
        out.extend_from_slice(bytes);
    }
    fn replace(bytes: &[u8], wanted: u32, replacement: Option<&[u8]>) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cursor = 0;
        while cursor < bytes.len() {
            let start = cursor;
            let (tag, kind) = decode_key(bytes, &mut cursor).unwrap();
            skip_field(bytes, &mut cursor, kind).unwrap();
            if tag != wanted {
                out.extend_from_slice(&bytes[start..cursor]);
            }
        }
        if let Some(replacement) = replacement {
            put_bytes(wanted as u8, replacement, &mut out);
        }
        out
    }
    fn encode_header(h: &TxHeader) -> Vec<u8> {
        let mut out = Vec::new();
        for (tag, n) in [
            (1, h.id),
            (3, h.ts as u64),
            (4, h.nentries as u64),
            (6, h.bl_tx_id),
            (8, h.version as u64),
        ] {
            put_number(tag, n, &mut out);
        }
        for (tag, bytes) in [(2, &h.prev_alh), (5, &h.e_h), (7, &h.bl_root)] {
            put_bytes(tag, bytes, &mut out);
        }
        if let Some(metadata) = &h.metadata {
            put_bytes(9, metadata, &mut out);
        }
        out
    }
    fn encode_tx(tx: &Tx) -> Vec<u8> {
        let mut out = Vec::new();
        if let Some(header) = &tx.header {
            put_bytes(1, &encode_header(header), &mut out);
        }
        for entry in &tx.entries {
            let mut raw = Vec::new();
            put_bytes(1, &entry.key, &mut raw);
            put_bytes(2, &entry.h_value, &mut raw);
            put_number(3, entry.v_len as u64, &mut raw);
            if let Some(metadata) = &entry.metadata {
                let mut md = Vec::new();
                if metadata.deleted {
                    put_number(1, 1, &mut md);
                }
                if metadata.non_indexable {
                    put_number(3, 1, &mut md);
                }
                if metadata.unsupported_fields {
                    put_number(9, 1, &mut md);
                }
                put_bytes(4, &md, &mut raw);
            }
            if !entry.value.is_empty() {
                put_bytes(5, &entry.value, &mut raw);
            }
            put_bytes(2, &raw, &mut out);
        }
        out
    }
    fn encode_state(state: &ImmutableState) -> Vec<u8> {
        let mut out = Vec::new();
        put_bytes(1, state.db.as_bytes(), &mut out);
        put_number(2, state.tx_id, &mut out);
        put_bytes(3, &state.tx_hash, &mut out);
        if let Some(signature) = &state.signature {
            let mut sig = Vec::new();
            put_bytes(1, &signature.public_key, &mut sig);
            put_bytes(2, &signature.signature, &mut sig);
            put_bytes(4, &sig, &mut out);
        }
        out
    }

    #[test]
    fn all_live_widths_bind_requested_values_and_reply_signatures() {
        for width in WIDTHS {
            let response = VerifiableTx::decode(&tx_bytes(width)).unwrap();
            let mut requested = kvs(width);
            requested.reverse(); // Request order is not a trusted tree index.
            verify_requested_entries(
                response.tx.as_ref().unwrap(),
                prepare_entries(&requested).unwrap(),
            )
            .unwrap();
            let state = authenticate_response(&response, "defaultdb", &pin()).unwrap();
            assert_eq!(state.tx_hash, saved(width).tx_hash);
        }
    }

    #[test]
    fn live_sequential_writes_advance_only_after_save_and_never_fetch_current_after_write() {
        let mut bodies = vec![state_bytes(1)];
        bodies.extend(WIDTHS.into_iter().skip(1).map(tx_bytes));
        let mut transport = Transport::new(bodies);
        let mut store = Store {
            state: Some(saved(1)),
            ..Store::default()
        };
        {
            let mut writer =
                VerifiedWriter::open(client(&mut transport, &mut store), pin()).unwrap();
            for (index, width) in WIDTHS.into_iter().enumerate().skip(1) {
                let persisted = writer.write(kvs(width)).unwrap();
                assert_eq!(persisted.tx_id, index as u64 + 1);
                assert_eq!(persisted.tx_hash, saved(width).tx_hash);
                assert_eq!(writer.state(), Some(&persisted));
            }
        }
        assert_eq!(store.saves, 27);
        assert_eq!(transport.calls.len(), 28);
        assert_eq!(transport.calls[0].0, method::CURRENT_STATE);
        for (index, (method, body)) in transport.calls.iter().enumerate().skip(1) {
            assert_eq!(method, method::VERIFIABLE_SET);
            assert_eq!(number(&body[5..], 2), index as u64);
        }
    }

    #[test]
    fn cold_write_uses_zero_and_checks_captured_identity_dual_proof() {
        // Captured VerifiableGet's embedded transaction carries an identity
        // proof at tx2, exactly the write profile for proveSince=0.
        let identity = field(&load("proof_vectors", "inclusion_v1_w0002.bin"), 2);
        let mut transport = Transport::new(vec![state_bytes(1), identity]);
        let mut store = Store::default();
        {
            let mut writer =
                VerifiedWriter::open(client(&mut transport, &mut store), pin()).unwrap();
            assert!(writer.state().is_none());
            assert_eq!(writer.write(kvs(2)).unwrap().tx_id, 2);
        }
        assert_eq!(number(&transport.calls[1].1[5..], 2), 0);
        assert_eq!(store.saves, 1);
    }

    #[test]
    fn boot_forward_history_is_authenticated_without_saving_or_advancing_anchor() {
        let proof = field(&load("proof_vectors", "dual_v1_0001_0028.bin"), 2);
        let mut transport = Transport::new(vec![state_bytes(1024), proof]);
        let original = saved(1);
        let mut store = Store {
            state: Some(original.clone()),
            ..Store::default()
        };
        {
            let writer = VerifiedWriter::open(client(&mut transport, &mut store), pin()).unwrap();
            assert_eq!(writer.state(), Some(&original));
            assert_eq!(writer.observed_tx_id(), 28);
        }
        assert_eq!(store.saves, 0);
        assert_eq!(store.state, Some(original));
        assert_eq!(transport.calls[1].0, method::VERIFIABLE_TX_BY_ID);
        assert_eq!(number(&transport.calls[1].1[5..], 1), 28);
        assert_eq!(number(&transport.calls[1].1[5..], 2), 1);
    }

    #[test]
    fn malformed_or_wrong_database_saved_state_fails_before_network() {
        let original = saved(1);
        let mut cases = Vec::new();
        let mut changed = original.clone();
        changed.db = "other".into();
        cases.push(changed);
        let mut changed = original.clone();
        changed.tx_id = 0;
        cases.push(changed);
        let mut changed = original.clone();
        changed.tx_hash.pop();
        cases.push(changed);
        let mut changed = original.clone();
        changed.public_key[0] = 3;
        cases.push(changed);
        let mut changed = original.clone();
        changed.signature.clear();
        cases.push(changed);
        let mut changed = original;
        changed.signature[8] ^= 1;
        cases.push(changed);
        for state in cases {
            let mut transport = Transport::default();
            let mut store = Store {
                state: Some(state),
                ..Store::default()
            };
            assert!(VerifiedWriter::open(client(&mut transport, &mut store), pin()).is_err());
            assert!(transport.calls.is_empty());
            assert_eq!(store.saves, 0);
        }
    }

    #[test]
    fn boot_rejects_unsigned_wrong_database_wrong_pin_and_rollback() {
        let unsigned = replace(&state_bytes(1), 4, None);
        let wrong_db = replace(&state_bytes(1), 1, Some(b"other"));
        for body in [unsigned, wrong_db] {
            let mut transport = Transport::new(vec![body]);
            let mut store = Store::default();
            assert!(VerifiedWriter::open(client(&mut transport, &mut store), pin()).is_err());
            assert_eq!(transport.calls.len(), 1);
            assert_eq!(store.saves, 0);
        }
        let mut transport = Transport::new(vec![state_bytes(1)]);
        let mut store = Store::default();
        assert!(matches!(
            VerifiedWriter::open(client(&mut transport, &mut store), [0; 32]),
            Err(ClientError::VerificationAt {
                stage: VerificationStage::Signature,
                error: VerifyError::PubkeyFingerprintMismatch
            })
        ));
        let mut transport = Transport::new(vec![state_bytes(1)]);
        let mut store = Store {
            state: Some(saved(2)),
            ..Store::default()
        };
        assert!(matches!(
            VerifiedWriter::open(client(&mut transport, &mut store), pin()),
            Err(ClientError::RollbackSuspected {
                local_tx_id: 2,
                remote_tx_id: 1
            })
        ));
        assert_eq!(store.saves, 0);
    }

    #[test]
    fn local_anchor_preflight_reuses_the_authenticating_boot_checks_without_io() {
        assert_eq!(verify_saved_anchor(None, "defaultdb", &pin()), Ok(()));
        assert_eq!(
            verify_saved_anchor(Some(&saved(1)), "defaultdb", &pin()),
            Ok(())
        );
        assert_eq!(
            verify_saved_anchor(None, "", &pin()),
            Err(signature(VerifyError::Malformed))
        );
        assert_eq!(
            verify_saved_anchor(Some(&saved(1)), "other", &pin()),
            Err(signature(VerifyError::Mismatch))
        );
        assert_eq!(
            verify_saved_anchor(Some(&saved(1)), "defaultdb", &[0; 32]),
            Err(signature(VerifyError::PubkeyFingerprintMismatch))
        );
        let mut zero = saved(1);
        zero.tx_id = 0;
        assert_eq!(
            verify_saved_anchor(Some(&zero), "defaultdb", &pin()),
            Err(signature(VerifyError::Malformed))
        );
        let mut bad = saved(1);
        bad.tx_hash[0] ^= 1;
        assert_eq!(
            verify_saved_anchor(Some(&bad), "defaultdb", &pin()),
            Err(signature(VerifyError::BadSignature))
        );
    }

    #[test]
    fn signed_equal_height_fork_and_wrong_historical_target_are_rejected() {
        // A different authentic historical dataset signed by the same pinned
        // development key supplies a genuinely signed competing tx1 hash.
        let fork = VerifiableTx::decode(&load("advance_vectors", "anchor_tx_0001.pb")).unwrap();
        let fork = authenticate_response(&fork, "defaultdb", &pin()).unwrap();
        assert_ne!(fork.tx_hash, saved(1).tx_hash);
        let mut transport = Transport::new(vec![encode_state(&fork)]);
        let mut store = Store {
            state: Some(saved(1)),
            ..Store::default()
        };
        assert!(matches!(
            VerifiedWriter::open(client(&mut transport, &mut store), pin()),
            Err(ClientError::VerificationAt {
                stage: VerificationStage::Consistency,
                error: VerifyError::Mismatch
            })
        ));
        let mut transport = Transport::new(vec![state_bytes(2), tx_bytes(3)]);
        let mut store = Store {
            state: Some(saved(1)),
            ..Store::default()
        };
        assert!(matches!(
            VerifiedWriter::open(client(&mut transport, &mut store), pin()),
            Err(ClientError::VerificationAt {
                stage: VerificationStage::Consistency,
                error: VerifyError::Mismatch
            })
        ));
        assert_eq!(store.saves, 0);
    }

    #[test]
    fn invalid_requested_keys_or_metadata_never_issue_write_rpc() {
        let mut empty_key = kvs(1);
        empty_key[0].key.clear();
        let duplicate = vec![kvs(1)[0].clone(), kvs(1)[0].clone()];
        let mut metadata = kvs(1);
        metadata[0].metadata = Some(KVMetadata {
            unsupported_fields: true,
            ..KVMetadata::default()
        });
        for request in [Vec::new(), empty_key, duplicate, metadata] {
            let mut transport = Transport::new(vec![state_bytes(1)]);
            let mut store = Store::default();
            {
                let mut writer =
                    VerifiedWriter::open(client(&mut transport, &mut store), pin()).unwrap();
                assert!(matches!(
                    writer.write(request),
                    Err(ClientError::VerificationAt {
                        stage: VerificationStage::Inclusion,
                        ..
                    })
                ));
            }
            assert_eq!(transport.calls.len(), 1);
            assert_eq!(store.saves, 0);
        }
    }

    #[test]
    fn real_write_failures_retain_the_actual_verification_stage() {
        let raw = tx_bytes(2);
        for (field_number, stage) in [
            (1, VerificationStage::Inclusion),
            (2, VerificationStage::Consistency),
            (3, VerificationStage::Signature),
        ] {
            let mut transport =
                Transport::new(vec![state_bytes(1), replace(&raw, field_number, None)]);
            let mut store = Store {
                state: Some(saved(1)),
                ..Store::default()
            };
            {
                let mut writer =
                    VerifiedWriter::open(client(&mut transport, &mut store), pin()).unwrap();
                assert_eq!(
                    writer.write(kvs(2)),
                    Err(ClientError::VerificationAt {
                        stage,
                        error: VerifyError::MissingField
                    })
                );
                assert_eq!(writer.state().unwrap().tx_id, 1);
                assert_eq!(writer.observed_tx_id(), 1);
            }
            assert_eq!(store.saves, 0);
        }
    }

    #[test]
    fn nested_wire_failure_keeps_exact_offset_and_cannot_advance_or_save_anchor() {
        let mut transport = Transport::new(vec![
            state_bytes(1),
            alloc::vec![0x0a, 3, 0x0a, 1, 0x80, 0x1a, 0],
        ]);
        let mut store = Store {
            state: Some(saved(1)),
            ..Store::default()
        };
        {
            let mut writer =
                VerifiedWriter::open(client(&mut transport, &mut store), pin()).unwrap();
            assert_eq!(
                writer.write(kvs(2)),
                Err(ClientError::WireAt {
                    error: crate::immudb::WireError::Truncated,
                    byte_offset: 5,
                })
            );
            assert_eq!(writer.state(), Some(&saved(1)));
            assert_eq!(writer.observed_tx_id(), 1);
        }
        assert_eq!(store.saves, 0);
        assert_eq!(transport.calls.len(), 2);
    }

    #[test]
    fn exact_prefix_value_and_empty_metadata_domains_are_enforced() {
        let response = VerifiableTx::decode(&tx_bytes(2)).unwrap();
        let tx = response.tx.unwrap();
        let mut empty = kvs(2);
        for kv in &mut empty {
            kv.metadata = Some(KVMetadata::default());
        }
        verify_requested_entries(&tx, prepare_entries(&empty).unwrap()).unwrap();
        for prefix_key in [false, true] {
            let mut request = kvs(2);
            if prefix_key {
                request[0].key.insert(0, 0);
            } else {
                request[0].value.insert(0, 0);
            }
            assert!(verify_requested_entries(&tx, prepare_entries(&request).unwrap()).is_err());
        }
        let entry = prepare_entries(&[KeyValue {
            key: b"a".to_vec(),
            value: Vec::new(),
            metadata: None,
        }])
        .unwrap()
        .pop_first()
        .unwrap()
        .1;
        assert_eq!(entry.key, b"\0a");
        assert_eq!(entry.v_len, 1);
        assert_eq!(entry.h_value, smallaios_security::sha2::sha256(&[0]));
    }

    #[test]
    fn missing_proof_signature_or_requested_records_never_persist() {
        let raw = tx_bytes(2);
        let mut cases = vec![
            replace(&raw, 1, None),
            replace(&raw, 2, None),
            replace(&raw, 3, None),
        ];
        let mut bad_signature = raw.clone();
        *bad_signature.last_mut().unwrap() ^= 1;
        cases.push(bad_signature);
        let no_target = replace(&field(&raw, 2), 2, None);
        cases.push(replace(&raw, 2, Some(&no_target)));
        let no_linear = replace(&field(&raw, 2), 7, None);
        cases.push(replace(&raw, 2, Some(&no_linear)));
        let tx = VerifiableTx::decode(&raw).unwrap().tx.unwrap();
        let mut mutations = Vec::new();
        let mut changed = tx.clone();
        changed.entries.pop();
        mutations.push(changed);
        let mut changed = tx.clone();
        changed.entries.push(changed.entries[0].clone());
        mutations.push(changed);
        let mut changed = tx.clone();
        changed.entries.reverse();
        mutations.push(changed);
        let mut changed = tx.clone();
        changed.entries[1] = changed.entries[0].clone();
        mutations.push(changed);
        let mut changed = tx.clone();
        changed.entries[0].key[0] = 1;
        mutations.push(changed);
        let mut changed = tx.clone();
        changed.entries[0].h_value[0] ^= 1;
        mutations.push(changed);
        let mut changed = tx.clone();
        changed.entries[0].v_len += 1;
        mutations.push(changed);
        let mut changed = tx.clone();
        changed.entries[0].metadata = Some(KVMetadata {
            deleted: true,
            ..KVMetadata::default()
        });
        mutations.push(changed);
        let mut changed = tx;
        changed.header.as_mut().unwrap().metadata = Some(vec![1]);
        mutations.push(changed);
        cases.extend(
            mutations
                .iter()
                .map(|tx| replace(&raw, 1, Some(&encode_tx(tx)))),
        );
        for response in cases {
            let mut transport = Transport::new(vec![state_bytes(1), response]);
            let mut store = Store {
                state: Some(saved(1)),
                ..Store::default()
            };
            {
                let mut writer =
                    VerifiedWriter::open(client(&mut transport, &mut store), pin()).unwrap();
                assert!(writer.write(kvs(2)).is_err());
                assert_eq!(writer.state().unwrap().tx_id, 1);
                assert_eq!(writer.observed_tx_id(), 1);
            }
            assert_eq!(store.saves, 0);
            assert_eq!(transport.calls.len(), 2);
        }
    }

    #[test]
    fn save_failure_keeps_anchor_but_replay_cannot_pass_freshness_floor() {
        let mut transport = Transport::new(vec![state_bytes(1), tx_bytes(2), tx_bytes(2)]);
        let mut store = Store {
            state: Some(saved(1)),
            fail_after_replace: true,
            ..Store::default()
        };
        {
            let mut writer =
                VerifiedWriter::open(client(&mut transport, &mut store), pin()).unwrap();
            assert_eq!(
                writer.write(kvs(2)),
                Err(ClientError::StatePersist(StateStoreError::Io))
            );
            assert_eq!(writer.state().unwrap().tx_id, 1);
            assert_eq!(writer.observed_tx_id(), 2);
            assert_eq!(
                writer.write(kvs(2)),
                Err(ClientError::VerificationAt {
                    stage: VerificationStage::Consistency,
                    error: VerifyError::Mismatch
                })
            );
            assert_eq!(writer.state().unwrap().tx_id, 1);
        }
        assert_eq!(store.saves, 1);
        assert_eq!(store.state.unwrap().tx_id, 2);
        assert_eq!(number(&transport.calls[1].1[5..], 2), 1);
        assert_eq!(number(&transport.calls[2].1[5..], 2), 1);
    }

    #[test]
    fn failed_transport_does_not_advance_anchor_or_freshness_floor() {
        let mut transport = Transport::new(vec![state_bytes(1)]);
        transport.replies.push_back(Err(TransportError::Io));
        transport.replies.push_back(Ok(state_bytes(1)));
        transport.replies.push_back(Ok(tx_bytes(2)));
        let mut store = Store {
            state: Some(saved(1)),
            ..Store::default()
        };
        {
            let mut writer =
                VerifiedWriter::open(client(&mut transport, &mut store), pin()).unwrap();
            assert_eq!(
                writer.write(kvs(2)),
                Err(ClientError::Transport(TransportError::Io))
            );
            assert_eq!(writer.observed_tx_id(), 1);
            assert_eq!(writer.write(kvs(2)).unwrap().tx_id, 2);
        }
        assert_eq!(store.saves, 1);
        assert_eq!(transport.calls[2].0, method::CURRENT_STATE);
        // The retry sends the same keys and values against the same anchor.
        assert_eq!(transport.calls[1], transport.calls[3]);
        assert_eq!(number(&transport.calls[1].1[5..], 2), 1);
    }

    /// The reply to a write was lost after the server committed it. The next
    /// write authenticates that newer head against the saved anchor first, and
    /// only the retry's own verified reply is saved.
    #[test]
    fn retry_after_a_lost_reply_authenticates_the_committed_head_first() {
        // The server advanced to transaction 2 meanwhile; the retry commits
        // as 28, with a captured proof from the saved transaction 1.
        let proof = field(&load("proof_vectors", "dual_v1_0001_0028.bin"), 2);
        let mut transport = Transport::new(vec![state_bytes(1)]);
        transport.replies.extend([
            Err(TransportError::Io),
            Err(TransportError::ConnectFailed),
            Ok(state_bytes(2)),
            Ok(tx_bytes(2)),
            Ok(proof),
        ]);
        let mut store = Store {
            state: Some(saved(1)),
            ..Store::default()
        };
        {
            let mut writer =
                VerifiedWriter::open(client(&mut transport, &mut store), pin()).unwrap();
            for error in [TransportError::Io, TransportError::ConnectFailed] {
                assert_eq!(writer.write(kvs(1024)), Err(ClientError::Transport(error)));
                assert_eq!(writer.state(), Some(&saved(1)));
                assert_eq!(writer.observed_tx_id(), 1);
            }
            assert_eq!(writer.write(kvs(1024)).unwrap().tx_id, 28);
        }
        assert_eq!(store.saves, 1);
        let methods: Vec<_> = transport.calls.iter().map(|call| call.0.as_str()).collect();
        assert_eq!(
            methods,
            [
                method::CURRENT_STATE,
                method::VERIFIABLE_SET,
                method::CURRENT_STATE, // connect failed again
                method::CURRENT_STATE,
                method::VERIFIABLE_TX_BY_ID,
                method::VERIFIABLE_SET,
            ]
        );
        assert_eq!(transport.calls[1], transport.calls[5]);
    }

    /// A server that lost history while the exporter was disconnected gets no
    /// records, and is reported as a rollback.
    #[test]
    fn retry_sends_nothing_to_a_server_that_lost_history() {
        // Behind the saved anchor, behind the head seen at startup, or
        // without a signature.
        let unsigned = replace(&state_bytes(2), 4, None);
        for (anchor, open_head, retry_head, expected) in [
            (Some(2), state_bytes(2), state_bytes(1), Some((2, 1))),
            (None, state_bytes(2), state_bytes(1), Some((2, 1))),
            (Some(2), state_bytes(2), unsigned, None),
        ] {
            let mut transport = Transport::new(vec![open_head]);
            transport
                .replies
                .extend([Err(TransportError::Io), Ok(retry_head)]);
            let mut store = Store {
                state: anchor.map(saved),
                ..Store::default()
            };
            {
                let mut writer =
                    VerifiedWriter::open(client(&mut transport, &mut store), pin()).unwrap();
                assert!(writer.write(kvs(3)).is_err());
                let error = writer.write(kvs(3)).unwrap_err();
                match expected {
                    Some((local_tx_id, remote_tx_id)) => assert_eq!(
                        error,
                        ClientError::RollbackSuspected {
                            local_tx_id,
                            remote_tx_id
                        }
                    ),
                    None => assert!(matches!(error, ClientError::VerificationAt { .. })),
                }
                assert_eq!(writer.observed_tx_id(), 2);
            }
            assert_eq!(store.saves, 0);
            assert_eq!(transport.calls.len(), 3);
            assert_eq!(transport.calls[2].0, method::CURRENT_STATE);
        }
    }
}
