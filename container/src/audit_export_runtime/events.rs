// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Locally durable exporter events and a real, read-only fingerprint snapshot.
//!
//! This is not a Zenoh publisher. A future production MetricsSource can read
//! the snapshot without inventing a second ring or synthetic local metrics.
//! EventSink receives state only after VerifiedWriter verifies and saves it;
//! this adapter additionally persists the local state event before exposing it.

use super::config_surface::timestamp_ns;
use super::local_audit::{self, SharedRing};
use super::worker::EventSink;
use smallaios_audit_export::fingerprint::ImmudbStatePayload;
use smallaios_audit_export::immudb::client::{ClientError, VerificationStage};
use smallaios_audit_export::immudb::state::{PersistedState, StateStoreError};
use smallaios_audit_export::immudb::transport::TransportError;
use smallaios_audit_export::immudb::verify::VerifyError;
use smallaios_audit_export::pipeline::{HaltReason, SelfAudit};
use smallaios_audit_export::verbs;
use smallaios_mgmt::audit::{
    AuditAction, AuditRecord, AuditSurface, CheckpointSigner, Flusher, JsonValue, Ring,
};
use smallaios_mgmt::surface_zenoh::telemetry::{AuditFingerprint, ImmudbState};
use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Default)]
struct RemoteState {
    latest: Option<ImmudbState>,
    sealed: bool,
}

/// One exporter generation's last locally recorded verified remote state.
/// Clones share the same generation; clear permanently seals every clone.
#[derive(Clone, Default)]
pub(super) struct SharedRemoteState(Arc<Mutex<RemoteState>>);

impl SharedRemoteState {
    pub(super) fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> io::Result<MutexGuard<'_, RemoteState>> {
        self.0
            .lock()
            .map_err(|_| io::Error::other("audit export remote state poisoned"))
    }

    pub(super) fn snapshot(&self) -> io::Result<Option<ImmudbState>> {
        Ok(self.lock()?.latest.clone())
    }

    /// Disable/reset permanently invalidates this generation. A late RPC can
    /// still append a local event, but cannot make its state visible again.
    /// Re-enable must construct a fresh SharedRemoteState for the new worker.
    pub(super) fn clear(&self) -> io::Result<()> {
        let mut state = self.lock()?;
        state.latest = None;
        state.sealed = true;
        Ok(())
    }

    fn publish_after_persist(&self, next: ImmudbState) -> io::Result<()> {
        let mut state = self.lock()?;
        if !state.sealed {
            state.latest = Some(next);
        }
        Ok(())
    }

    /// Read the actual local head and remote projection in ring -> state lock
    /// order, the same order used when committing state events. This provides
    /// a coherent local/remote pair without publishing anything to a network.
    /// An empty ring has no event-driven fingerprint to report.
    pub(super) fn fingerprint(
        &self,
        ring: &SharedRing,
        ts_ns: u64,
    ) -> io::Result<Option<AuditFingerprint>> {
        let ring = local_audit::lock(ring)?;
        if ring.is_empty() {
            return Ok(None);
        }
        Ok(Some(AuditFingerprint {
            ts_ns,
            hex_fingerprint: ring.chain_head_hex(),
            record_count: ring.record_count(),
            immudb_state: self.snapshot()?,
        }))
    }
}

pub(super) struct RingEventSink {
    ring: SharedRing,
    remote: SharedRemoteState,
}

impl RingEventSink {
    pub(super) fn new(ring: SharedRing, remote: SharedRemoteState) -> Self {
        Self { ring, remote }
    }

    fn append(&mut self, record: AuditRecord) -> io::Result<()> {
        append_and_flush(&mut *local_audit::lock(&self.ring)?, record)?;
        local_audit::maintain(&self.ring);
        Ok(())
    }

    /// Rotate the local log if it is due, also when nothing is being appended.
    pub(super) fn maintain(&self) {
        local_audit::maintain(&self.ring);
    }

    pub(super) fn client_failure(&mut self, error: &ClientError) -> io::Result<()> {
        self.append(client_record(error, timestamp_ns()))
    }

    /// The boot anchor is locally audited, but does not represent a successful
    /// VerifiableSet in this generation and must not populate the snapshot.
    pub(super) fn state_init(&mut self, initial_tx_id: u64) -> io::Result<()> {
        self.append(event_record(
            timestamp_ns(),
            verbs::AUDIT_EXPORT_STATE_INIT,
            0,
            BTreeMap::from([("initial_tx_id".into(), JsonValue::UInt(initial_tx_id))]),
        ))
    }
}

impl EventSink for RingEventSink {
    fn self_audit(&mut self, event: SelfAudit) -> io::Result<()> {
        self.append(self_record(event, timestamp_ns())?)
    }

    fn client_failure(&mut self, error: &ClientError) -> io::Result<()> {
        RingEventSink::client_failure(self, error)
    }

    fn persisted_state(&mut self, state: &PersistedState, observed_ts_ns: u64) -> io::Result<()> {
        // Projection deliberately excludes the public key and all transport
        // credentials. The caller's verification/save precondition is not a
        // claim that this data-only adapter performs cryptographic validation.
        let projected = project_state(state, observed_ts_ns);
        persist_remote(
            &mut *local_audit::lock(&self.ring)?,
            &self.remote,
            projected,
        )?;
        local_audit::maintain(&self.ring);
        Ok(())
    }
}

fn project_state(state: &PersistedState, observed_ts_ns: u64) -> ImmudbState {
    let payload = ImmudbStatePayload::from_persisted(state, observed_ts_ns);
    ImmudbState {
        db: payload.db,
        tx_id: payload.tx_id,
        tx_hash_hex: payload.tx_hash_hex,
        signature_hex: payload.signature_hex,
        observed_ts_ns: payload.observed_ts_ns,
    }
}

fn persist_remote<F: Flusher, S: CheckpointSigner>(
    ring: &mut Ring<F, S>,
    remote: &SharedRemoteState,
    state: ImmudbState,
) -> io::Result<()> {
    let extra = BTreeMap::from([
        ("db".into(), JsonValue::String(state.db.clone())),
        ("tx_id".into(), JsonValue::UInt(state.tx_id)),
        (
            "tx_hash_hex".into(),
            JsonValue::String(state.tx_hash_hex.clone()),
        ),
        (
            "signature_hex".into(),
            JsonValue::String(state.signature_hex.clone()),
        ),
        (
            "observed_ts_ns".into(),
            JsonValue::UInt(state.observed_ts_ns),
        ),
    ]);
    append_and_flush(
        ring,
        event_record(state.observed_ts_ns, verbs::IMMUDB_STATE, 0, extra),
    )?;
    remote.publish_after_persist(state)
}

fn append_and_flush<F: Flusher, S: CheckpointSigner>(
    ring: &mut Ring<F, S>,
    record: AuditRecord,
) -> io::Result<()> {
    // No network operations occur while the caller holds its ring guard.
    // A failed flush is fatal to the worker; an already appended local record
    // is not rolled back, and the remote snapshot remains unchanged.
    ring.append(record)
        .map_err(|_| io::Error::other("append audit export event"))?;
    ring.flush_now()
        .map_err(|_| io::Error::other("flush audit export event"))
}

fn event_record(
    ts_ns: u64,
    verb: &str,
    code: i32,
    extra: BTreeMap<String, JsonValue>,
) -> AuditRecord {
    AuditRecord {
        ts_ns,
        who: "audit-export".into(),
        surface: AuditSurface::Kernel,
        action: AuditAction::CustomWithExtra {
            name: verb.into(),
            extra,
        },
        before: JsonValue::Null,
        after: JsonValue::Null,
        code,
        prev_hash: [0; 32],
        hash: [0; 32],
        signature: Vec::new(),
    }
}

fn self_record(event: SelfAudit, ts_ns: u64) -> io::Result<AuditRecord> {
    let mut extra = BTreeMap::new();
    let (verb, code) = match event {
        SelfAudit::AttemptOk => (verbs::AUDIT_EXPORT_ATTEMPT, 0),
        SelfAudit::AttemptRetry { code } => (verbs::AUDIT_EXPORT_ATTEMPT, retry_errno(code)?),
        SelfAudit::Overflow { dropped } => {
            extra.insert("dropped".into(), JsonValue::UInt(u64::from(dropped)));
            (verbs::AUDIT_EXPORT_OVERFLOW, 0)
        }
        // Coarse pipeline events carry no proof subreason, transaction IDs or
        // decoder offset. Do not invent those fields; detailed client errors
        // use the dedicated callback instead.
        SelfAudit::Halted(HaltReason::Unauthenticated) => (verbs::AUDIT_EXPORT_ATTEMPT, -13),
        SelfAudit::Halted(HaltReason::ProofFailure) => (verbs::AUDIT_EXPORT_PROOF_FAILURE, -74),
        SelfAudit::Halted(HaltReason::RollbackSuspected) => {
            (verbs::AUDIT_EXPORT_ROLLBACK_SUSPECTED, -116)
        }
        SelfAudit::Halted(HaltReason::DecodeFailure) => (verbs::AUDIT_EXPORT_DECODE_FAILURE, -74),
    };
    Ok(event_record(ts_ns, verb, code, extra))
}

fn client_record(error: &ClientError, ts_ns: u64) -> AuditRecord {
    let mut extra = BTreeMap::new();
    let (verb, code) = match error {
        ClientError::Grpc { status, .. } => {
            extra.insert("grpc_status".into(), JsonValue::UInt(u64::from(*status)));
            match status {
                4 => (verbs::AUDIT_EXPORT_ATTEMPT, -110),
                8 => (verbs::AUDIT_EXPORT_ATTEMPT, -28),
                14 => (verbs::AUDIT_EXPORT_ATTEMPT, -113),
                7 | 16 => (verbs::AUDIT_EXPORT_ATTEMPT, -13),
                _ => (verbs::AUDIT_EXPORT_DECODE_FAILURE, -74),
            }
        }
        ClientError::RollbackSuspected {
            local_tx_id,
            remote_tx_id,
        } => {
            extra.insert("local_tx_id".into(), JsonValue::UInt(*local_tx_id));
            extra.insert("remote_tx_id".into(), JsonValue::UInt(*remote_tx_id));
            (verbs::AUDIT_EXPORT_ROLLBACK_SUSPECTED, -116)
        }
        ClientError::VerificationAt { stage, error } => {
            let reason = if *error == VerifyError::PubkeyFingerprintMismatch {
                "pubkey_mismatch"
            } else {
                match stage {
                    VerificationStage::Signature => "signature",
                    VerificationStage::Inclusion => "inclusion",
                    VerificationStage::Consistency => "consistency",
                }
            };
            extra.insert("failure_reason".into(), JsonValue::String(reason.into()));
            // The wire contract distinguishes an inclusion exchange mismatch
            // (-EBADE) from a bad signed/proof message (-EBADMSG). These are
            // SmallAIOS/Linux errno values, independent of the host libc.
            let code = if reason == "inclusion" { -52 } else { -74 };
            (verbs::AUDIT_EXPORT_PROOF_FAILURE, code)
        }
        ClientError::Verification(error) => {
            // These variants have an unambiguous origin even when produced
            // by a legacy caller. Generic Mismatch/Malformed errors do not.
            let reason = match error {
                VerifyError::BadSignature | VerifyError::BadSignatureFormat => Some("signature"),
                VerifyError::PubkeyFingerprintMismatch => Some("pubkey_mismatch"),
                _ => None,
            };
            if let Some(reason) = reason {
                extra.insert("failure_reason".into(), JsonValue::String(reason.into()));
            }
            (verbs::AUDIT_EXPORT_PROOF_FAILURE, -74)
        }
        ClientError::Transport(TransportError::Timeout) => (verbs::AUDIT_EXPORT_ATTEMPT, -110),
        ClientError::Transport(TransportError::ConnectFailed | TransportError::Io)
        | ClientError::StatePersist(StateStoreError::Io | StateStoreError::NotFound) => {
            (verbs::AUDIT_EXPORT_ATTEMPT, -5)
        }
        // A TLS failure does not identify a signed-state signature failure.
        ClientError::Transport(TransportError::TlsHandshake) => {
            (verbs::AUDIT_EXPORT_PROOF_FAILURE, -74)
        }
        ClientError::WireAt { byte_offset, .. } => {
            // Offset is recorded by the protobuf decoder, relative to the
            // response body (not including the five-byte gRPC frame prefix).
            extra.insert("byte_offset".into(), JsonValue::UInt(*byte_offset as u64));
            (verbs::AUDIT_EXPORT_DECODE_FAILURE, -74)
        }
        ClientError::Wire(_)
        | ClientError::Transport(TransportError::Http2)
        | ClientError::StatePersist(StateStoreError::Corrupt) => {
            // These older error variants carry no decoder byte offset.
            (verbs::AUDIT_EXPORT_DECODE_FAILURE, -74)
        }
    };
    // Never serialize raw errors or server-controlled gRPC messages: they may
    // contain credentials or arbitrary response text. Only typed metadata is
    // admitted to the authenticated local log.
    event_record(ts_ns, verb, code, extra)
}

/// Audit codes use Linux/POSIX-style negative errno, not the host OS's libc
/// values (macOS errno numbers differ). Worker retry codes are either an
/// already-negative errno or gRPC 4/8/14: timeout/full/unreachable. Auth 7/16
/// maps to EACCES. Unknown positive statuses are not plausible retry events.
fn retry_errno(code: i32) -> io::Result<i32> {
    match code {
        code if code < 0 => Ok(code),
        4 => Ok(-110),
        8 => Ok(-28),
        14 => Ok(-113),
        7 | 16 => Ok(-13),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid audit export retry code",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::super::tap::AuditTap;
    use super::*;
    use smallaios_audit_export::{config::Config, handoff};
    use smallaios_mgmt::audit::{FlusherError, NoopSigner};
    use std::time::Instant;

    fn fixture() -> (
        tempfile::TempDir,
        SharedRing,
        SharedRemoteState,
        RingEventSink,
    ) {
        let dir = tempfile::TempDir::new().unwrap();
        let ring = Arc::new(Mutex::new(
            local_audit::open(&dir.path().join("audit/log.jsonl")).unwrap(),
        ));
        let remote = SharedRemoteState::new();
        let sink = RingEventSink::new(Arc::clone(&ring), remote.clone());
        (dir, ring, remote, sink)
    }

    fn saved(tx_id: u64) -> PersistedState {
        PersistedState {
            db: "audit\"\\\ncontrol".into(),
            tx_id,
            tx_hash: vec![0xab; 32],
            signature: vec![0xcd; 64],
            // Projection must not accidentally serialize credential/trust data.
            public_key: b"not-for-audit-projection".to_vec(),
        }
    }

    fn metadata(record: &AuditRecord) -> &BTreeMap<String, JsonValue> {
        let AuditAction::CustomWithExtra { extra, .. } = &record.action else {
            panic!("typed top-level extra required");
        };
        extra
    }

    #[test]
    fn successful_state_is_durable_full_width_and_replayable() {
        let (dir, ring, remote, mut sink) = fixture();
        assert!(remote.fingerprint(&ring, 1).unwrap().is_none());
        sink.self_audit(SelfAudit::AttemptOk).unwrap();
        let state = saved(u64::MAX);
        sink.persisted_state(&state, u64::MAX).unwrap();
        let projected = remote.snapshot().unwrap().unwrap();
        assert_eq!(projected, project_state(&state, u64::MAX));
        let (head, count) = {
            let ring = local_audit::lock(&ring).unwrap();
            let records = ring.snapshot();
            assert_eq!(records.len(), 2);
            assert_eq!(records[0].action.render(), verbs::AUDIT_EXPORT_ATTEMPT);
            let event = records[1];
            assert_eq!(event.action.render(), verbs::IMMUDB_STATE);
            assert_eq!(event.surface, AuditSurface::Kernel);
            assert_eq!(event.code, 0);
            assert_eq!(event.after, JsonValue::Null);
            assert_eq!(metadata(event)["tx_id"], JsonValue::UInt(u64::MAX));
            assert_eq!(metadata(event)["observed_ts_ns"], JsonValue::UInt(u64::MAX));
            assert_eq!(metadata(event)["db"], JsonValue::String(state.db.clone()));
            assert_eq!(event.prev_hash, records[0].hash);
            (ring.chain_head_hex(), ring.record_count())
        };
        let fingerprint = remote.fingerprint(&ring, 789).unwrap().unwrap();
        assert_eq!(fingerprint.hex_fingerprint, head);
        assert_eq!(fingerprint.record_count, count);
        assert_eq!(fingerprint.ts_ns, 789);
        assert_eq!(fingerprint.immudb_state, Some(projected));
        let path = dir.path().join("audit/log.jsonl");
        let lines = std::fs::read_to_string(&path).unwrap();
        assert_eq!(lines.lines().count(), 2);
        assert!(lines.contains("\"extra\":{\"db\":"));
        assert!(lines.contains("\"tx_id\":18446744073709551615"));
        assert!(!lines.contains("not-for-audit-projection"));
        assert!(!lines.contains("public_key"));
        drop(sink);
        drop(ring);
        let restored = local_audit::open(&path).unwrap();
        assert_eq!(restored.record_count(), count);
        assert_eq!(restored.chain_head_hex(), head);
        // Replaying the local ring does not seed a new remote generation.
        assert!(SharedRemoteState::new().snapshot().unwrap().is_none());
    }

    #[test]
    fn boot_anchor_does_not_claim_a_successful_export() {
        let (_dir, ring, remote, mut sink) = fixture();
        sink.state_init(u64::MAX).unwrap();
        assert!(remote.snapshot().unwrap().is_none());
        let ring = local_audit::lock(&ring).unwrap();
        let event = ring.latest().unwrap();
        assert_eq!(event.action.render(), verbs::AUDIT_EXPORT_STATE_INIT);
        assert_eq!(metadata(event)["initial_tx_id"], JsonValue::UInt(u64::MAX));
    }

    #[test]
    fn detailed_failure_origins_and_rollback_ids_are_not_guessed() {
        let (dir, ring, remote, mut sink) = fixture();
        for (stage, error, reason, code) in [
            (
                VerificationStage::Signature,
                VerifyError::BadSignature,
                "signature",
                -74,
            ),
            (
                VerificationStage::Inclusion,
                VerifyError::Mismatch,
                "inclusion",
                -52,
            ),
            (
                VerificationStage::Consistency,
                VerifyError::Mismatch,
                "consistency",
                -74,
            ),
            (
                VerificationStage::Signature,
                VerifyError::PubkeyFingerprintMismatch,
                "pubkey_mismatch",
                -74,
            ),
        ] {
            sink.client_failure(&ClientError::VerificationAt { stage, error })
                .unwrap();
            let ring = local_audit::lock(&ring).unwrap();
            let event = ring.latest().unwrap();
            assert_eq!(event.action.render(), verbs::AUDIT_EXPORT_PROOF_FAILURE);
            assert_eq!(event.code, code);
            assert_eq!(
                metadata(event)["failure_reason"],
                JsonValue::String(reason.into())
            );
        }
        sink.client_failure(&ClientError::RollbackSuspected {
            local_tx_id: u64::MAX,
            remote_tx_id: u64::MAX - 1,
        })
        .unwrap();
        {
            let ring = local_audit::lock(&ring).unwrap();
            let event = ring.latest().unwrap();
            assert_eq!(
                event.action.render(),
                verbs::AUDIT_EXPORT_ROLLBACK_SUSPECTED
            );
            assert_eq!(event.code, -116);
            assert_eq!(metadata(event)["local_tx_id"], JsonValue::UInt(u64::MAX));
            assert_eq!(
                metadata(event)["remote_tx_id"],
                JsonValue::UInt(u64::MAX - 1)
            );
        }
        for error in [
            ClientError::Verification(VerifyError::Mismatch),
            ClientError::Transport(TransportError::TlsHandshake),
            ClientError::Wire(smallaios_audit_export::immudb::WireError::Truncated),
        ] {
            sink.client_failure(&error).unwrap();
            assert!(metadata(local_audit::lock(&ring).unwrap().latest().unwrap()).is_empty());
        }
        assert!(remote.snapshot().unwrap().is_none());
        let head = local_audit::lock(&ring).unwrap().chain_head();
        drop(sink);
        drop(ring);
        assert_eq!(
            local_audit::open(&dir.path().join("audit/log.jsonl"))
                .unwrap()
                .chain_head(),
            head
        );
    }

    #[test]
    fn generic_worker_trait_dispatch_preserves_detailed_failure_once() {
        fn worker_callback<E: EventSink>(events: &mut E, error: &ClientError) {
            events.client_failure(error).unwrap();
        }

        let (_dir, ring, _remote, mut sink) = fixture();
        worker_callback(
            &mut sink,
            &ClientError::VerificationAt {
                stage: VerificationStage::Consistency,
                error: VerifyError::Mismatch,
            },
        );
        worker_callback(
            &mut sink,
            &ClientError::RollbackSuspected {
                local_tx_id: u64::MAX,
                remote_tx_id: 123,
            },
        );
        let ring = local_audit::lock(&ring).unwrap();
        let records = ring.snapshot();
        assert_eq!(records.len(), 2);
        assert_eq!(
            metadata(records[0])["failure_reason"],
            JsonValue::String("consistency".into())
        );
        assert_eq!(
            metadata(records[1])["local_tx_id"],
            JsonValue::UInt(u64::MAX)
        );
        assert_eq!(metadata(records[1])["remote_tx_id"], JsonValue::UInt(123));
    }

    #[test]
    fn grpc_errno_mapping_never_logs_server_messages() {
        use smallaios_audit_export::immudb::client::RetryClass;

        let (dir, ring, _remote, mut sink) = fixture();
        for (status, code) in [(4, -110), (8, -28), (14, -113), (7, -13), (16, -13)] {
            sink.client_failure(&ClientError::Grpc {
                status,
                class: RetryClass::Retry,
                message: Some("bearer SECRET_SERVER_MESSAGE".into()),
            })
            .unwrap();
            let ring = local_audit::lock(&ring).unwrap();
            let event = ring.latest().unwrap();
            assert_eq!(event.action.render(), verbs::AUDIT_EXPORT_ATTEMPT);
            assert_eq!(event.code, code);
            assert_eq!(
                metadata(event)["grpc_status"],
                JsonValue::UInt(u64::from(status))
            );
            assert!(!event.to_jsonl().contains("SECRET_SERVER_MESSAGE"));
        }
        let text = std::fs::read_to_string(dir.path().join("audit/log.jsonl")).unwrap();
        assert!(!text.contains("SECRET_SERVER_MESSAGE"));
        assert_eq!(text.lines().count(), 5);
    }

    /// The entry-limit rejection (gRPC UNKNOWN, status 2, observed live
    /// against immudb v1.11.0) is recorded as a decode failure that carries
    /// `grpc_status`, as the pipeline spec's entry-limit scenario requires.
    #[test]
    fn entry_limit_rejection_records_decode_failure_with_grpc_status() {
        use smallaios_audit_export::immudb::client::RetryClass;

        let (_dir, ring, _remote, mut sink) = fixture();
        sink.client_failure(&ClientError::Grpc {
            status: 2,
            class: RetryClass::HardFail,
            message: Some("max number of entries per tx exceeded".into()),
        })
        .unwrap();
        let ring = local_audit::lock(&ring).unwrap();
        let event = ring.latest().unwrap();
        assert_eq!(event.action.render(), verbs::AUDIT_EXPORT_DECODE_FAILURE);
        assert_eq!(event.code, -74);
        assert_eq!(metadata(event)["grpc_status"], JsonValue::UInt(2));
        assert!(!event.to_jsonl().contains("max number of entries"));
    }

    #[test]
    fn located_decode_failure_keeps_exact_body_offset_through_trait_dispatch() {
        let (_dir, ring, _remote, mut sink) = fixture();
        EventSink::client_failure(
            &mut sink,
            &ClientError::WireAt {
                error: smallaios_audit_export::immudb::WireError::Truncated,
                byte_offset: 98765,
            },
        )
        .unwrap();
        let ring = local_audit::lock(&ring).unwrap();
        let record = ring.latest().unwrap();
        assert_eq!(record.action.render(), verbs::AUDIT_EXPORT_DECODE_FAILURE);
        assert_eq!(record.code, -74);
        assert_eq!(metadata(record)["byte_offset"], JsonValue::UInt(98765));
        assert_eq!(ring.record_count(), 1);
    }

    #[test]
    fn every_self_event_has_exact_verb_errno_and_typed_metadata() {
        let (_dir, ring, _remote, mut sink) = fixture();
        for (event, verb, code) in [
            (SelfAudit::AttemptOk, verbs::AUDIT_EXPORT_ATTEMPT, 0),
            (
                SelfAudit::AttemptRetry { code: 4 },
                verbs::AUDIT_EXPORT_ATTEMPT,
                -110,
            ),
            (
                SelfAudit::AttemptRetry { code: 8 },
                verbs::AUDIT_EXPORT_ATTEMPT,
                -28,
            ),
            (
                SelfAudit::AttemptRetry { code: 14 },
                verbs::AUDIT_EXPORT_ATTEMPT,
                -113,
            ),
            (
                SelfAudit::AttemptRetry { code: -5 },
                verbs::AUDIT_EXPORT_ATTEMPT,
                -5,
            ),
            (
                SelfAudit::AttemptRetry { code: 7 },
                verbs::AUDIT_EXPORT_ATTEMPT,
                -13,
            ),
            (
                SelfAudit::AttemptRetry { code: 16 },
                verbs::AUDIT_EXPORT_ATTEMPT,
                -13,
            ),
            (
                SelfAudit::Halted(HaltReason::Unauthenticated),
                verbs::AUDIT_EXPORT_ATTEMPT,
                -13,
            ),
            (
                SelfAudit::Halted(HaltReason::ProofFailure),
                verbs::AUDIT_EXPORT_PROOF_FAILURE,
                -74,
            ),
            (
                SelfAudit::Halted(HaltReason::RollbackSuspected),
                verbs::AUDIT_EXPORT_ROLLBACK_SUSPECTED,
                -116,
            ),
            (
                SelfAudit::Halted(HaltReason::DecodeFailure),
                verbs::AUDIT_EXPORT_DECODE_FAILURE,
                -74,
            ),
            (
                SelfAudit::Overflow { dropped: u32::MAX },
                verbs::AUDIT_EXPORT_OVERFLOW,
                0,
            ),
        ] {
            sink.self_audit(event).unwrap();
            let ring = local_audit::lock(&ring).unwrap();
            let record = ring.latest().unwrap();
            assert_eq!(record.action.render(), verb);
            assert_eq!(record.code, code);
            if verb == verbs::AUDIT_EXPORT_OVERFLOW {
                assert_eq!(
                    metadata(record)["dropped"],
                    JsonValue::UInt(u64::from(u32::MAX))
                );
            } else {
                // No invented proof reason, rollback IDs or byte offsets.
                assert!(metadata(record).is_empty());
            }
        }
        let before = local_audit::lock(&ring).unwrap().record_count();
        assert_eq!(
            sink.self_audit(SelfAudit::AttemptRetry { code: 99 })
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(local_audit::lock(&ring).unwrap().record_count(), before);
    }

    #[test]
    fn all_seven_self_verbs_chain_locally_without_default_feedback() {
        let (dir, ring, _remote, mut sink) = fixture();
        let (producer, mut receiver) = handoff::channel(4096).unwrap();
        let config = Config::default();
        let (tap, control) = AuditTap::new(
            producer,
            config.include_actions,
            config.exclude_actions,
            Instant::now(),
        );
        local_audit::lock(&ring)
            .unwrap()
            .set_subscriber(Box::new(tap));
        for event in [
            SelfAudit::AttemptOk,
            SelfAudit::Overflow { dropped: 7 },
            SelfAudit::Halted(HaltReason::ProofFailure),
            SelfAudit::Halted(HaltReason::RollbackSuspected),
            SelfAudit::Halted(HaltReason::DecodeFailure),
        ] {
            sink.self_audit(event).unwrap();
        }
        sink.state_init(9).unwrap();
        sink.persisted_state(&saved(10), 999).unwrap();
        assert!(receiver.begin_batch(10, 3).unwrap().is_none());
        assert_eq!(control.rejected(), 0);
        {
            let mut ring = local_audit::lock(&ring).unwrap();
            assert_eq!(ring.record_count(), 7);
            assert!(ring
                .snapshot()
                .iter()
                .all(|record| !record.action.is_denial()));
            ring.append(event_record(1000, "ordinary_event", 0, BTreeMap::new()))
                .unwrap();
            ring.flush_now().unwrap();
        }
        let batch = receiver.begin_batch(10, 3).unwrap().unwrap();
        assert_eq!(batch.records.len(), 1);
        assert_eq!(&batch.records[0].payload[..8], &8u64.to_le_bytes());
        let record = local_audit::decode_record(&batch.records[0].payload[8..]).unwrap();
        assert_eq!(record.action.render(), "ordinary_event");
        receiver.acknowledge(batch.ticket).unwrap();
        let count = local_audit::lock(&ring).unwrap().record_count();
        let head = local_audit::lock(&ring).unwrap().chain_head();
        drop(sink);
        drop(ring);
        let restored = local_audit::open(&dir.path().join("audit/log.jsonl")).unwrap();
        assert_eq!(restored.record_count(), count);
        assert_eq!(restored.chain_head(), head);
    }

    #[test]
    fn clear_seals_clones_and_late_success_cannot_repopulate() {
        let (_dir, ring, remote, mut old_sink) = fixture();
        old_sink.persisted_state(&saved(1), 10).unwrap();
        let clone = remote.clone();
        clone.clear().unwrap();
        old_sink.persisted_state(&saved(2), 20).unwrap();
        assert!(remote.snapshot().unwrap().is_none());
        assert!(remote
            .fingerprint(&ring, 21)
            .unwrap()
            .unwrap()
            .immudb_state
            .is_none());
        assert_eq!(local_audit::lock(&ring).unwrap().record_count(), 2);
        let fresh = SharedRemoteState::new();
        let mut new_sink = RingEventSink::new(Arc::clone(&ring), fresh.clone());
        new_sink.persisted_state(&saved(3), 30).unwrap();
        assert_eq!(fresh.snapshot().unwrap().unwrap().tx_id, 3);
        assert!(remote.snapshot().unwrap().is_none());
    }

    struct FaultFlusher {
        remote: SharedRemoteState,
        expected: Option<ImmudbState>,
        write_fails: bool,
        flush_fails: bool,
        flushes: usize,
    }

    impl Flusher for FaultFlusher {
        fn write_line(&mut self, _: &str, _: bool) -> Result<(), FlusherError> {
            assert_eq!(self.remote.snapshot().unwrap(), self.expected);
            if self.write_fails {
                Err(FlusherError::Io("injected append failure"))
            } else {
                Ok(())
            }
        }

        fn flush(&mut self) -> Result<(), FlusherError> {
            assert_eq!(self.remote.snapshot().unwrap(), self.expected);
            self.flushes += 1;
            if self.flush_fails {
                Err(FlusherError::Io("injected fsync failure"))
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn append_and_flush_failures_never_publish_unpersisted_state() {
        for (write_fails, flush_fails) in [(true, false), (false, true), (false, false)] {
            let remote = SharedRemoteState::new();
            let old = project_state(&saved(9), 90);
            remote.publish_after_persist(old.clone()).unwrap();
            let flusher = FaultFlusher {
                remote: remote.clone(),
                expected: Some(old.clone()),
                write_fails,
                flush_fails,
                flushes: 0,
            };
            let mut ring = Ring::new(flusher, NoopSigner, 0);
            let next = project_state(&saved(10), 100);
            let result = persist_remote(&mut ring, &remote, next.clone());
            if write_fails || flush_fails {
                assert!(result.is_err());
                assert_eq!(remote.snapshot().unwrap(), Some(old));
            } else {
                result.unwrap();
                assert_eq!(remote.snapshot().unwrap(), Some(next));
            }
            assert_eq!(ring.record_count(), u64::from(!write_fails));
            assert_eq!(ring.flusher().flushes, usize::from(!write_fails));
        }
    }

    #[test]
    fn oversize_state_metadata_is_rejected_without_snapshot_change() {
        let (_dir, ring, remote, mut sink) = fixture();
        let mut state = saved(5);
        state.db = "x".repeat(5000);
        assert!(sink.persisted_state(&state, 5).is_err());
        assert!(remote.snapshot().unwrap().is_none());
        assert_eq!(local_audit::lock(&ring).unwrap().record_count(), 0);
    }
}
