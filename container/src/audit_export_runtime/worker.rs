// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! One synchronous production exporter step, without startup/thread ownership.
//!
//! A batch stays resident in the single handoff reservoir while its owned copy
//! is encoded and passed to VerifiedWriter. Only that writer's verified AND
//! durably saved success can reach queue acknowledgement. Local audit/telemetry
//! failures also prevent acknowledgement and permanently stop this worker.
//! The last verified durable state remains visible even if later work fails.
//!
//! The caller must not hold a local audit-ring lock while invoking drive_once:
//! the writer can perform network and filesystem I/O. EventSink is called only
//! before or after that I/O, never from within it; sink implementations acquire
//! their own short-lived ring/publication access and durably flush local events.
//! Startup, lifecycle replacement, periodic auth-halt reminders and scheduling
//! are deliberately outside this one-step engine.

use super::batcher::{Action, Batcher};
use super::envelope;
use smallaios_audit_export::handoff::{Receiver, SnapshotError};
use smallaios_audit_export::immudb::client::{ClientError, GrpcStatus, RetryClass};
use smallaios_audit_export::immudb::schema::KeyValue;
use smallaios_audit_export::immudb::state::{PersistedState, StateStore, StateStoreError};
use smallaios_audit_export::immudb::transport::{GrpcTransport, TransportError};
use smallaios_audit_export::immudb::verified_write::VerifiedWriter;
use smallaios_audit_export::pipeline::{HaltReason, PipelineConfig, SelfAudit, SendOutcome};
use smallaios_mgmt::host_identity::HostId;
use std::io;

/// Local integration boundary. Errors are fatal, never advisory log failures.
pub(super) trait EventSink {
    /// Append and durably flush the typed self-audit event before returning Ok.
    /// This method must not keep a ring lock after it returns.
    fn self_audit(&mut self, event: SelfAudit) -> io::Result<()>;

    /// Append and flush exactly one failed-attempt event, retaining the actual
    /// client evidence. Production sinks override this method to encode proof
    /// stage, rollback IDs and any available wire diagnostic. The default is a
    /// scheduling-only fallback for sinks that do not persist detailed events.
    fn client_failure(&mut self, error: &ClientError) -> io::Result<()> {
        let event = match classify(error) {
            SendOutcome::Retry { code } => SelfAudit::AttemptRetry { code },
            SendOutcome::Halt(reason) => SelfAudit::Halted(reason),
            SendOutcome::Success { .. } => unreachable!("client failure classified as success"),
        };
        self.self_audit(event)
    }

    /// Expose the authenticated, durably saved state to the real telemetry
    /// source. If this also appends a local state event, flush it before Ok.
    /// This is never called for a raw RPC reply, boot observation, or failed save.
    fn persisted_state(&mut self, state: &PersistedState, observed_ts_ns: u64) -> io::Result<()>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FatalReason {
    LocalEventPersistence,
    QueueInvariant,
    WriterAnchorMismatch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum LastResult {
    Pending,
    Success { tx_id: u64 },
    Retry { code: i32 },
    Halted(HaltReason),
    Fatal(FatalReason),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Status {
    /// Authenticated saved anchor, not the latest unrelated server head. On
    /// explicit initial binding this is hydrated from VerifiedWriter's anchor.
    pub last_verified_state: Option<PersistedState>,
    /// Present for a write verified and saved in this worker's lifetime only.
    pub last_verified_observed_ts_ns: Option<u64>,
    /// Last actual attempt/fatal result; an idle poll does not erase it.
    pub last_result: LastResult,
    /// Local-chain ordinal of the newest record acknowledged by this worker.
    /// Batches are FIFO, so every retained record at or below it was exported.
    pub last_acked_ordinal: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Idle,
    Sent { records: usize, tx_id: u64 },
    Retry { code: i32 },
    Halted(HaltReason),
}

#[derive(Debug)]
pub(super) enum WorkerError {
    /// Preserve the original local I/O failure and any unexpected ticket
    /// release failure. Either condition permanently disables this worker.
    LocalEvent {
        source: io::Error,
        release_error: Option<&'static str>,
    },
    Snapshot(SnapshotError),
    BatchInvariant(&'static str),
    WriterAnchorMismatch,
    NotBound,
    AlreadyBound,
    Stopped(FatalReason),
}

/// Kept private: production drive_once accepts the actual VerifiedWriter, not
/// an arbitrary user-supplied implementation that could claim unverified success.
trait VerifiedSink {
    fn state(&self) -> Option<&PersistedState>;
    fn write_verified(&mut self, kvs: Vec<KeyValue>) -> Result<PersistedState, ClientError>;
}

impl<T: GrpcTransport, S: StateStore> VerifiedSink for VerifiedWriter<'_, T, S> {
    fn state(&self) -> Option<&PersistedState> {
        VerifiedWriter::state(self)
    }

    fn write_verified(&mut self, kvs: Vec<KeyValue>) -> Result<PersistedState, ClientError> {
        VerifiedWriter::write(self, kvs)
    }
}

pub(super) struct Worker {
    batcher: Batcher,
    host_id: HostId,
    last_persisted_tx_id: u64,
    anchor_initialized: bool,
    fatal: Option<FatalReason>,
    status: Status,
}

impl Worker {
    pub(super) fn new(
        receiver: Receiver,
        config: PipelineConfig,
        host_id: HostId,
        last_persisted_tx_id: u64,
    ) -> Self {
        Self {
            batcher: Batcher::new(receiver, config, last_persisted_tx_id),
            host_id,
            last_persisted_tx_id,
            anchor_initialized: false,
            fatal: None,
            status: Status {
                last_verified_state: None,
                last_verified_observed_ts_ns: None,
                last_result: LastResult::Pending,
                last_acked_ordinal: None,
            },
        }
    }

    pub(super) fn status(&self) -> &Status {
        &self.status
    }

    /// Bind once after authenticated startup, without replacing the pending
    /// reservoir. A fresh lifecycle worker is constructed with anchor ID zero;
    /// a nonzero constructor ID is supported only if it agrees with this state.
    /// Merely observing a current server head never creates a persisted anchor.
    pub(super) fn bind_initial_state<T: GrpcTransport, S: StateStore>(
        &mut self,
        writer: &VerifiedWriter<'_, T, S>,
    ) -> Result<(), WorkerError> {
        self.bind_saved_state(writer.state())
    }

    fn bind_saved_state(&mut self, state: Option<&PersistedState>) -> Result<(), WorkerError> {
        self.check_running()?;
        if self.anchor_initialized {
            return Err(WorkerError::AlreadyBound);
        }
        let tx_id = state.map_or(0, |state| state.tx_id);
        if self.last_persisted_tx_id == 0 {
            self.batcher
                .initialize_anchor(tx_id)
                .map_err(WorkerError::BatchInvariant)?;
        } else if self.last_persisted_tx_id != tx_id {
            self.stop(FatalReason::WriterAnchorMismatch);
            return Err(WorkerError::WriterAnchorMismatch);
        }
        self.last_persisted_tx_id = tx_id;
        self.status.last_verified_state = state.cloned();
        self.anchor_initialized = true;
        Ok(())
    }

    /// Clear a remote halt/backoff only after an explicit configuration/token
    /// reload. The lifecycle MUST additionally preserve the outgoing writer's
    /// observed_tx_id freshness floor and require the new authenticated writer
    /// to meet it before calling this method. Here the full saved anchor must
    /// still match exactly; fatal local failures cannot be resumed.
    pub(super) fn resume_after_reload<T: GrpcTransport, S: StateStore>(
        &mut self,
        writer: &VerifiedWriter<'_, T, S>,
    ) -> Result<(), WorkerError> {
        self.resume_with_sink(writer)
    }

    fn resume_with_sink<W: VerifiedSink>(&mut self, writer: &W) -> Result<(), WorkerError> {
        self.check_running()?;
        self.check_anchor(writer)?;
        self.batcher
            .resume_after_reload()
            .map_err(WorkerError::BatchInvariant)?;
        self.status.last_result = LastResult::Pending;
        Ok(())
    }

    /// Same-capacity live policy changes retain the queue, retry deadline and
    /// saved anchor. Reconfiguration never clears a halt or fatal error.
    pub(super) fn reconfigure(&mut self, config: PipelineConfig) -> Result<(), &'static str> {
        self.batcher.reconfigure(config)
    }

    /// Frozen-clock compatibility entry point for deterministic tests. Runtime
    /// callers use drive_once_with_clock so network duration is not subtracted
    /// from the retry delay and successful-state timestamps follow persistence.
    pub(super) fn drive_once<T: GrpcTransport, S: StateStore, E: EventSink>(
        &mut self,
        now_ms: u64,
        observed_ts_ns: u64,
        writer: &mut VerifiedWriter<'_, T, S>,
        events: &mut E,
    ) -> Result<Step, WorkerError> {
        self.drive_with_sink(now_ms, observed_ts_ns, writer, events)
    }

    /// Clock returns monotonic milliseconds and UTC observation nanoseconds.
    /// It is sampled at polling and again after the write/save has completed.
    pub(super) fn drive_once_with_clock<T: GrpcTransport, S: StateStore, E: EventSink>(
        &mut self,
        writer: &mut VerifiedWriter<'_, T, S>,
        events: &mut E,
        clock: impl FnMut() -> (u64, u64),
    ) -> Result<Step, WorkerError> {
        self.drive_with_clock(writer, events, clock)
    }

    fn drive_with_sink<W: VerifiedSink, E: EventSink>(
        &mut self,
        now_ms: u64,
        observed_ts_ns: u64,
        writer: &mut W,
        events: &mut E,
    ) -> Result<Step, WorkerError> {
        self.drive_with_clock(writer, events, || (now_ms, observed_ts_ns))
    }

    fn drive_with_clock<W: VerifiedSink, E: EventSink>(
        &mut self,
        writer: &mut W,
        events: &mut E,
        mut clock: impl FnMut() -> (u64, u64),
    ) -> Result<Step, WorkerError> {
        self.check_running()?;
        self.check_anchor(writer)?;
        let (now_ms, _) = clock();
        let records = match self.batcher.poll(now_ms) {
            Ok(Action::Idle) => return Ok(Step::Idle),
            Ok(Action::Halted(reason)) => return Ok(Step::Halted(reason)),
            Ok(Action::Dispatch(records)) => records,
            Err(error) => {
                self.stop(FatalReason::QueueInvariant);
                return Err(WorkerError::Snapshot(error));
            }
        };
        let kvs = match records
            .iter()
            .map(|record| envelope::encode(self.host_id, record))
            .collect::<io::Result<Vec<_>>>()
        {
            Ok(kvs) => kvs,
            Err(_) => {
                let (now_ms, _) = clock();
                return self.resolve_failure(
                    now_ms,
                    SendOutcome::Halt(HaltReason::DecodeFailure),
                    events,
                );
            }
        };
        if !envelope::request_fits(&kvs) {
            let (now_ms, _) = clock();
            return self.resolve_failure(
                now_ms,
                SendOutcome::Halt(HaltReason::DecodeFailure),
                events,
            );
        }
        // No event sink is invoked during network/state-store work. Keeping
        // this exact writer across retries preserves its saved anchor and its
        // independent freshness floor after an uncertain failed state save.
        let result = writer.write_verified(kvs);
        let (now_ms, observed_ts_ns) = clock();
        let saved = match result {
            Ok(saved) => saved,
            Err(error) => return self.resolve_client_failure(now_ms, &error, events),
        };
        if saved.tx_id <= self.last_persisted_tx_id {
            return self.resolve_failure(
                now_ms,
                SendOutcome::Halt(HaltReason::ProofFailure),
                events,
            );
        }
        // This is already authenticated durable state, even if local logging
        // or telemetry fails next. Do not replace it with a transient error.
        self.last_persisted_tx_id = saved.tx_id;
        self.status.last_verified_state = Some(saved.clone());
        self.status.last_verified_observed_ts_ns = Some(observed_ts_ns);

        if let Err(source) = events.self_audit(SelfAudit::AttemptOk) {
            return Err(self.local_failure(now_ms, source, true));
        }
        if let Err(source) = events.persisted_state(&saved, observed_ts_ns) {
            return Err(self.local_failure(now_ms, source, true));
        }
        let event = self.resolve(
            now_ms,
            SendOutcome::Success {
                new_tx_id: saved.tx_id,
            },
        )?;
        if event != SelfAudit::AttemptOk {
            self.stop(FatalReason::QueueInvariant);
            return Err(WorkerError::BatchInvariant("success unexpectedly halted"));
        }
        self.status.last_result = LastResult::Success { tx_id: saved.tx_id };
        // AuditTap prefixes every payload with its little-endian ordinal, and
        // envelope::encode above refused any record without one.
        self.status.last_acked_ordinal = records
            .last()
            .and_then(|record| record.payload.first_chunk())
            .map(|ordinal| u64::from_le_bytes(*ordinal));
        Ok(Step::Sent {
            records: records.len(),
            tx_id: saved.tx_id,
        })
    }

    /// Overflow accounting is explicit so lifecycle code can include the tap's
    /// rejected-new-record counter. It may run while remotely halted, but not
    /// after fatal local persistence/invariant failure. Batcher owns throttling.
    pub(super) fn report_overflow<E: EventSink>(
        &mut self,
        now_ms: u64,
        rejected_total: u64,
        events: &mut E,
    ) -> Result<bool, WorkerError> {
        self.check_running()?;
        let event = match self.batcher.overflow(now_ms, rejected_total) {
            Ok(event) => event,
            Err(error) => {
                self.stop(FatalReason::QueueInvariant);
                return Err(WorkerError::Snapshot(error));
            }
        };
        if let Some(event) = event {
            events
                .self_audit(event)
                .map_err(|source| self.local_failure(now_ms, source, false))?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn check_running(&self) -> Result<(), WorkerError> {
        match self.fatal {
            Some(reason) => Err(WorkerError::Stopped(reason)),
            None => Ok(()),
        }
    }

    fn check_anchor<W: VerifiedSink>(&mut self, writer: &W) -> Result<(), WorkerError> {
        if !self.anchor_initialized {
            return Err(WorkerError::NotBound);
        }
        let actual = writer.state();
        if actual.map_or(0, |state| state.tx_id) != self.last_persisted_tx_id
            || actual != self.status.last_verified_state.as_ref()
        {
            self.stop(FatalReason::WriterAnchorMismatch);
            return Err(WorkerError::WriterAnchorMismatch);
        }
        Ok(())
    }

    fn resolve_failure<E: EventSink>(
        &mut self,
        now_ms: u64,
        outcome: SendOutcome,
        events: &mut E,
    ) -> Result<Step, WorkerError> {
        let (step, event) = self.resolve_failed_batch(now_ms, outcome)?;
        events
            .self_audit(event)
            .map_err(|source| self.local_failure(now_ms, source, false))?;
        Ok(step)
    }

    fn resolve_client_failure<E: EventSink>(
        &mut self,
        now_ms: u64,
        error: &ClientError,
        events: &mut E,
    ) -> Result<Step, WorkerError> {
        let (step, _) = self.resolve_failed_batch(now_ms, classify(error))?;
        events
            .client_failure(error)
            .map_err(|source| self.local_failure(now_ms, source, false))?;
        Ok(step)
    }

    fn resolve_failed_batch(
        &mut self,
        now_ms: u64,
        outcome: SendOutcome,
    ) -> Result<(Step, SelfAudit), WorkerError> {
        let step = match &outcome {
            SendOutcome::Retry { code } => Step::Retry { code: *code },
            SendOutcome::Halt(reason) => Step::Halted(reason.clone()),
            SendOutcome::Success { .. } => {
                self.stop(FatalReason::QueueInvariant);
                return Err(WorkerError::BatchInvariant("success in failure resolver"));
            }
        };
        let event = self.resolve(now_ms, outcome)?;
        self.status.last_result = match &step {
            Step::Retry { code } => LastResult::Retry { code: *code },
            Step::Halted(reason) => LastResult::Halted(reason.clone()),
            _ => unreachable!("failure step was classified above"),
        };
        Ok((step, event))
    }

    fn resolve(&mut self, now_ms: u64, outcome: SendOutcome) -> Result<SelfAudit, WorkerError> {
        match self.batcher.resolve(now_ms, outcome) {
            Ok(event) => Ok(event),
            Err(error) => {
                self.stop(FatalReason::QueueInvariant);
                Err(WorkerError::BatchInvariant(error))
            }
        }
    }

    fn local_failure(&mut self, now_ms: u64, source: io::Error, outstanding: bool) -> WorkerError {
        self.stop(FatalReason::LocalEventPersistence);
        // Retry here only releases the outstanding ticket without ack. The
        // fatal latch prevents ever following its backoff/retrying this worker;
        // no retry event is emitted through the already failing local sink.
        let release_error = if outstanding {
            self.batcher
                .resolve(now_ms, SendOutcome::Retry { code: -5 })
                .err()
        } else {
            None
        };
        WorkerError::LocalEvent {
            source,
            release_error,
        }
    }

    fn stop(&mut self, reason: FatalReason) {
        self.fatal = Some(reason);
        self.status.last_result = LastResult::Fatal(reason);
    }
}

pub(super) fn classify(error: &ClientError) -> SendOutcome {
    match error {
        ClientError::Transport(TransportError::ConnectFailed | TransportError::Io) => {
            SendOutcome::Retry { code: -5 }
        }
        ClientError::Transport(TransportError::Timeout) => SendOutcome::Retry { code: -110 },
        ClientError::Transport(TransportError::TlsHandshake)
        | ClientError::Verification(_)
        | ClientError::VerificationAt { .. } => SendOutcome::Halt(HaltReason::ProofFailure),
        ClientError::Transport(TransportError::Http2)
        | ClientError::Wire(_)
        | ClientError::WireAt { .. }
        | ClientError::StatePersist(StateStoreError::Corrupt) => {
            SendOutcome::Halt(HaltReason::DecodeFailure)
        }
        ClientError::StatePersist(StateStoreError::Io | StateStoreError::NotFound) => {
            SendOutcome::Retry { code: -5 }
        }
        ClientError::RollbackSuspected { .. } => SendOutcome::Halt(HaltReason::RollbackSuspected),
        ClientError::Grpc { status, class, .. } => {
            let actual = GrpcStatus(*status).classify();
            if *class != actual {
                return SendOutcome::Halt(HaltReason::DecodeFailure);
            }
            match actual {
                RetryClass::Retry => SendOutcome::Retry {
                    code: *status as i32,
                }, // Only 4,8,14.
                RetryClass::HaltWithAudit => SendOutcome::Halt(HaltReason::Unauthenticated),
                RetryClass::HardFail | RetryClass::Ok => {
                    SendOutcome::Halt(HaltReason::DecodeFailure)
                }
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::config_surface;
    use super::*;
    use smallaios_audit_export::handoff::{self, AppendOutcome, Producer, FRAME_BYTES};
    use smallaios_audit_export::immudb::client::{method, ImmudbClient, VerificationStage};
    use smallaios_audit_export::immudb::transport::{Header, UnaryResponse};
    use smallaios_audit_export::immudb::{verify::VerifyError, WireError};
    use smallaios_mgmt::audit::{
        fingerprint_hex, serialize_for_hash, AuditAction, JsonValue, Ring,
    };
    use smallaios_security::sha2::sha256;
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    type Trace = Rc<RefCell<Vec<&'static str>>>;

    struct MockWriter {
        anchor: Option<PersistedState>,
        replies: VecDeque<Result<PersistedState, ClientError>>,
        requests: Vec<Vec<KeyValue>>,
        on_write: Option<Box<dyn FnMut()>>,
        trace: Trace,
    }

    impl MockWriter {
        fn new(replies: impl IntoIterator<Item = Result<PersistedState, ClientError>>) -> Self {
            Self {
                anchor: None,
                replies: replies.into_iter().collect(),
                requests: Vec::new(),
                on_write: None,
                trace: Rc::new(RefCell::new(Vec::new())),
            }
        }
    }

    impl VerifiedSink for MockWriter {
        fn state(&self) -> Option<&PersistedState> {
            self.anchor.as_ref()
        }

        fn write_verified(&mut self, kvs: Vec<KeyValue>) -> Result<PersistedState, ClientError> {
            self.trace.borrow_mut().push("write");
            self.requests.push(kvs);
            if let Some(callback) = &mut self.on_write {
                callback();
            }
            let reply = self.replies.pop_front().expect("unexpected extra write");
            // Model the actual VerifiedWriter contract: errors leave the saved
            // anchor unchanged; successful save precedes the return of success.
            if let Ok(state) = &reply {
                self.trace.borrow_mut().push("persist");
                self.anchor = Some(state.clone());
            } else {
                self.trace.borrow_mut().push("write-error");
            }
            reply
        }
    }

    #[derive(Default)]
    struct Events {
        audits: Vec<SelfAudit>,
        states: Vec<(PersistedState, u64)>,
        fail_audit: bool,
        fail_state: bool,
        on_state: Option<Box<dyn FnMut()>>,
        trace: Trace,
    }

    impl EventSink for Events {
        fn self_audit(&mut self, event: SelfAudit) -> io::Result<()> {
            self.trace.borrow_mut().push("audit");
            if self.fail_audit {
                return Err(io::Error::other("local audit flush failed"));
            }
            self.audits.push(event);
            Ok(())
        }

        fn persisted_state(
            &mut self,
            state: &PersistedState,
            observed_ts_ns: u64,
        ) -> io::Result<()> {
            self.trace.borrow_mut().push("telemetry");
            if self.fail_state {
                return Err(io::Error::other("local state event flush failed"));
            }
            if let Some(callback) = &mut self.on_state {
                callback();
            }
            self.states.push((state.clone(), observed_ts_ns));
            Ok(())
        }
    }

    fn state(tx_id: u64) -> PersistedState {
        PersistedState {
            db: "smallaios_audit".into(),
            tx_id,
            tx_hash: vec![tx_id as u8; 32],
            public_key: vec![4; 65],
            signature: vec![0x30; 70],
        }
    }

    fn host() -> HostId {
        "f47ac10b-58cc-4372-a567-0e02b2c3d479".parse().unwrap()
    }

    fn config(capacity: usize, batch_size: u32) -> PipelineConfig {
        PipelineConfig {
            batch_size,
            buffer_bytes: capacity,
            batch_interval_ms: 100,
            backoff_initial_ms: 10,
            backoff_cap_ms: 40,
            ..PipelineConfig::default()
        }
    }

    fn setup(capacity: usize, batch_size: u32) -> (Producer, Worker) {
        let (producer, receiver) = handoff::channel(capacity).unwrap();
        let mut worker = Worker::new(receiver, config(capacity, batch_size), host(), 0);
        worker.bind_saved_state(None).unwrap();
        (producer, worker)
    }

    fn committed() -> smallaios_mgmt::audit::AuditRecord {
        let mut ring = Ring::in_memory();
        ring.append(config_surface::record(
            123,
            "root:worker-test@tty".into(),
            AuditAction::ConfigWrite {
                path: "audit_export.exporter.database".into(),
            },
            JsonValue::String("old\nvalue".into()),
            JsonValue::String("new α".into()),
            0,
        ))
        .unwrap();
        ring.latest().unwrap().clone()
    }

    fn enqueue(producer: &mut Producer, now_ms: u64, ordinal: u64, jsonl: &str) {
        assert!(matches!(
            producer.try_append_parts(now_ms, &ordinal.to_le_bytes(), jsonl.as_bytes()),
            AppendOutcome::Accepted { .. }
        ));
    }

    #[test]
    fn exact_wrapped_batch_is_persisted_and_locally_reported_before_ack() {
        let record = committed();
        let jsonl = record.to_jsonl();
        let (mut producer, mut worker) = setup(4096, 1);
        enqueue(&mut producer, 0, 0x1234_5678_9abc_def0, &jsonl);
        let mut writer = MockWriter::new([Ok(state(1))]);
        let mut events = Events {
            trace: Rc::clone(&writer.trace),
            ..Events::default()
        };
        assert_eq!(
            worker
                .drive_with_sink(0, 999, &mut writer, &mut events)
                .unwrap(),
            Step::Sent {
                records: 1,
                tx_id: 1
            }
        );
        assert_eq!(writer.requests.len(), 1);
        let kv = &writer.requests[0][0];
        assert_eq!(
            kv.key,
            b"audit/f47ac10b-58cc-4372-a567-0e02b2c3d479/00000000000000000123/123456789abcdef0"
        );
        assert_eq!(kv.metadata, None);
        let expected = format!(
            "{{\"record\":{jsonl},\"local_sha3\":\"{}\",\"remote_sha256\":\"{}\"}}",
            fingerprint_hex(&record.hash),
            fingerprint_hex(&sha256(&serialize_for_hash(&record)))
        );
        assert_eq!(kv.value, expected.as_bytes());
        assert_eq!(
            *writer.trace.borrow(),
            vec!["write", "persist", "audit", "telemetry"]
        );
        assert_eq!(events.audits, vec![SelfAudit::AttemptOk]);
        assert_eq!(events.states, vec![(state(1), 999)]);
        assert_eq!(worker.status().last_verified_state, Some(state(1)));
        assert_eq!(worker.status().last_verified_observed_ts_ns, Some(999));
        assert_eq!(
            worker.status().last_acked_ordinal,
            Some(0x1234_5678_9abc_def0)
        );
        assert_eq!(
            worker.status().last_result,
            LastResult::Success { tx_id: 1 }
        );
        assert_eq!(
            worker
                .drive_with_sink(10_000, 1000, &mut writer, &mut events)
                .unwrap(),
            Step::Idle
        );
        assert_eq!(writer.requests.len(), 1);
        assert_eq!(
            worker.status().last_result,
            LastResult::Success { tx_id: 1 }
        );
    }

    #[test]
    fn thresholds_empty_and_halted_worker_never_send() {
        let (mut producer, mut worker) = setup(4096, 2);
        let mut writer = MockWriter::new([Err(ClientError::Verification(VerifyError::Mismatch))]);
        let mut events = Events::default();
        assert_eq!(
            worker
                .drive_with_sink(1000, 1, &mut writer, &mut events)
                .unwrap(),
            Step::Idle
        );
        enqueue(&mut producer, 10, 1, &committed().to_jsonl());
        assert_eq!(
            worker
                .drive_with_sink(109, 2, &mut writer, &mut events)
                .unwrap(),
            Step::Idle
        );
        assert!(writer.requests.is_empty());
        assert_eq!(
            worker
                .drive_with_sink(110, 3, &mut writer, &mut events)
                .unwrap(),
            Step::Halted(HaltReason::ProofFailure)
        );
        assert_eq!(
            worker
                .drive_with_sink(u64::MAX, 4, &mut writer, &mut events)
                .unwrap(),
            Step::Halted(HaltReason::ProofFailure)
        );
        assert_eq!(writer.requests.len(), 1);
        assert_eq!(
            events.audits,
            vec![SelfAudit::Halted(HaltReason::ProofFailure)]
        );
        assert!(events.states.is_empty());
    }

    #[test]
    fn failed_state_save_does_not_ack_and_retry_uses_the_same_key_value() {
        let (mut producer, mut worker) = setup(4096, 1);
        enqueue(&mut producer, 0, 123, &committed().to_jsonl());
        let mut writer = MockWriter::new([
            Err(ClientError::StatePersist(StateStoreError::Io)),
            Ok(state(3)),
        ]);
        let mut events = Events::default();
        assert_eq!(
            worker
                .drive_with_sink(0, 111, &mut writer, &mut events)
                .unwrap(),
            Step::Retry { code: -5 }
        );
        assert!(worker.status().last_verified_state.is_none());
        assert_eq!(worker.status().last_verified_observed_ts_ns, None);
        assert!(events.states.is_empty());
        assert_eq!(
            worker
                .drive_with_sink(9, 222, &mut writer, &mut events)
                .unwrap(),
            Step::Idle
        );
        assert_eq!(
            worker
                .drive_with_sink(10, 333, &mut writer, &mut events)
                .unwrap(),
            Step::Sent {
                records: 1,
                tx_id: 3
            }
        );
        assert_eq!(writer.requests[0], writer.requests[1]);
        assert_eq!(events.states, vec![(state(3), 333)]);
    }

    #[test]
    fn transient_failure_retains_previous_verified_state_and_observation_time() {
        let (mut producer, mut worker) = setup(4096, 1);
        let jsonl = committed().to_jsonl();
        enqueue(&mut producer, 0, 1, &jsonl);
        let mut writer = MockWriter::new([
            Ok(state(7)),
            Err(ClientError::Transport(TransportError::Timeout)),
        ]);
        let mut events = Events::default();
        worker
            .drive_with_sink(0, 50, &mut writer, &mut events)
            .unwrap();
        enqueue(&mut producer, 1, 2, &jsonl);
        assert_eq!(
            worker
                .drive_with_sink(1, 99, &mut writer, &mut events)
                .unwrap(),
            Step::Retry { code: -110 }
        );
        assert_eq!(worker.status().last_verified_state, Some(state(7)));
        assert_eq!(worker.status().last_verified_observed_ts_ns, Some(50));
        assert_eq!(
            worker.status().last_result,
            LastResult::Retry { code: -110 }
        );
        assert_eq!(events.states.len(), 1);
    }

    #[test]
    fn retry_after_overflow_uses_surviving_prefix_and_throttled_local_drop_count() {
        let jsonl = committed().to_jsonl();
        let capacity = FRAME_BYTES + 8 + jsonl.len();
        let (mut producer, mut worker) = setup(capacity, 1);
        enqueue(&mut producer, 0, 1, &jsonl);
        let mut writer = MockWriter::new([
            Err(ClientError::Transport(TransportError::Io)),
            Ok(state(2)),
        ]);
        let mut events = Events::default();
        worker
            .drive_with_sink(0, 0, &mut writer, &mut events)
            .unwrap();
        enqueue(&mut producer, 1, 2, &jsonl);
        enqueue(&mut producer, 2, 3, &jsonl);
        assert!(worker.report_overflow(2, 1, &mut events).unwrap());
        assert_eq!(
            events.audits.last(),
            Some(&SelfAudit::Overflow { dropped: 3 })
        );
        assert!(!worker.report_overflow(3, 2, &mut events).unwrap());
        assert_eq!(
            worker
                .drive_with_sink(10, 10, &mut writer, &mut events)
                .unwrap(),
            Step::Sent {
                records: 1,
                tx_id: 2
            }
        );
        assert!(writer.requests[0][0].key.ends_with(b"/0000000000000001"));
        assert!(writer.requests[1][0].key.ends_with(b"/0000000000000003"));
        assert!(worker.report_overflow(60_002, 2, &mut events).unwrap());
        assert_eq!(
            events.audits.last(),
            Some(&SelfAudit::Overflow { dropped: 1 })
        );
    }

    #[test]
    fn originals_remain_resident_during_write_and_local_publication() {
        for during_write in [true, false] {
            let jsonl = committed().to_jsonl();
            let capacity = FRAME_BYTES + 8 + jsonl.len();
            let (mut producer, mut worker) = setup(capacity, 1);
            enqueue(&mut producer, 0, 1, &jsonl);
            let mut writer = MockWriter::new([Ok(state(1)), Ok(state(2))]);
            let mut events = Events::default();
            let hook = Box::new(move || enqueue(&mut producer, 1, 2, &jsonl));
            if during_write {
                writer.on_write = Some(hook);
            } else {
                events.on_state = Some(hook);
            }
            worker
                .drive_with_sink(0, 10, &mut writer, &mut events)
                .unwrap();
            writer.on_write = None;
            events.on_state = None;
            assert!(worker.report_overflow(1, 0, &mut events).unwrap());
            assert_eq!(
                events.audits.last(),
                Some(&SelfAudit::Overflow { dropped: 1 })
            );
            worker
                .drive_with_sink(1, 11, &mut writer, &mut events)
                .unwrap();
            // Acknowledging the evicted original must not skip its replacement.
            assert!(writer.requests[1][0].key.ends_with(b"/0000000000000002"));
        }
    }

    #[test]
    fn every_error_classification_is_explicit_and_hard_fail_is_never_retried() {
        for error in [
            ClientError::Transport(TransportError::ConnectFailed),
            ClientError::Transport(TransportError::Io),
            ClientError::StatePersist(StateStoreError::Io),
            ClientError::StatePersist(StateStoreError::NotFound),
        ] {
            assert_eq!(classify(&error), SendOutcome::Retry { code: -5 });
        }
        assert_eq!(
            classify(&ClientError::Transport(TransportError::Timeout)),
            SendOutcome::Retry { code: -110 }
        );
        for (error, reason) in [
            (
                ClientError::Transport(TransportError::TlsHandshake),
                HaltReason::ProofFailure,
            ),
            (
                ClientError::Transport(TransportError::Http2),
                HaltReason::DecodeFailure,
            ),
            (
                ClientError::Wire(WireError::Truncated),
                HaltReason::DecodeFailure,
            ),
            (
                ClientError::WireAt {
                    error: WireError::VarintOverflow,
                    byte_offset: 34,
                },
                HaltReason::DecodeFailure,
            ),
            (
                ClientError::StatePersist(StateStoreError::Corrupt),
                HaltReason::DecodeFailure,
            ),
            (
                ClientError::Verification(VerifyError::Mismatch),
                HaltReason::ProofFailure,
            ),
            (
                ClientError::VerificationAt {
                    stage: VerificationStage::Inclusion,
                    error: VerifyError::Mismatch,
                },
                HaltReason::ProofFailure,
            ),
            (
                ClientError::RollbackSuspected {
                    local_tx_id: 2,
                    remote_tx_id: 1,
                },
                HaltReason::RollbackSuspected,
            ),
        ] {
            assert_eq!(classify(&error), SendOutcome::Halt(reason));
        }
        for status in (0..=17).chain([u32::MAX]) {
            let expected = match status {
                4 | 8 | 14 => SendOutcome::Retry {
                    code: status as i32,
                },
                7 | 16 => SendOutcome::Halt(HaltReason::Unauthenticated),
                _ => SendOutcome::Halt(HaltReason::DecodeFailure),
            };
            assert_eq!(
                classify(&ClientError::Grpc {
                    status,
                    class: GrpcStatus(status).classify(),
                    message: None
                }),
                expected
            );
        }
        assert_eq!(
            classify(&ClientError::Grpc {
                status: 7,
                class: RetryClass::Retry,
                message: None
            }),
            SendOutcome::Halt(HaltReason::DecodeFailure)
        );
    }

    #[test]
    fn halt_errors_emit_once_and_never_ack_retained_original() {
        let jsonl = committed().to_jsonl();
        for (error, reason) in [
            (
                ClientError::Grpc {
                    status: 7,
                    class: RetryClass::HaltWithAudit,
                    message: None,
                },
                HaltReason::Unauthenticated,
            ),
            (
                ClientError::Grpc {
                    status: 3,
                    class: RetryClass::HardFail,
                    message: None,
                },
                HaltReason::DecodeFailure,
            ),
            // immudb v1.11.0's answer to a 1,025-entry VerifiableSet (live
            // `immudb_default_entry_limit_controls`): UNKNOWN, a hard failure.
            (
                ClientError::Grpc {
                    status: 2,
                    class: RetryClass::HardFail,
                    message: None,
                },
                HaltReason::DecodeFailure,
            ),
            (
                ClientError::Wire(WireError::Truncated),
                HaltReason::DecodeFailure,
            ),
            (
                ClientError::Verification(VerifyError::Mismatch),
                HaltReason::ProofFailure,
            ),
            (
                ClientError::RollbackSuspected {
                    local_tx_id: 2,
                    remote_tx_id: 1,
                },
                HaltReason::RollbackSuspected,
            ),
        ] {
            let (mut producer, mut worker) = setup(FRAME_BYTES + 8 + jsonl.len(), 1);
            enqueue(&mut producer, 0, 1, &jsonl);
            let mut writer = MockWriter::new([Err(error)]);
            let mut events = Events::default();
            assert_eq!(
                worker
                    .drive_with_sink(0, 0, &mut writer, &mut events)
                    .unwrap(),
                Step::Halted(reason.clone())
            );
            enqueue(&mut producer, 1, 2, &jsonl);
            assert_eq!(
                worker
                    .drive_with_sink(u64::MAX, 0, &mut writer, &mut events)
                    .unwrap(),
                Step::Halted(reason.clone())
            );
            assert_eq!(writer.requests.len(), 1);
            assert_eq!(events.audits, vec![SelfAudit::Halted(reason)]);
            assert!(events.states.is_empty());
            assert!(worker.report_overflow(1, 0, &mut events).unwrap());
            assert_eq!(
                events.audits.last(),
                Some(&SelfAudit::Overflow { dropped: 1 })
            );
        }
    }

    #[test]
    fn malformed_envelope_halts_without_issuing_any_write() {
        let record = committed();
        let mut corrupt = record.clone();
        corrupt.hash[0] ^= 1;
        for (ordinal, jsonl) in [
            (0, record.to_jsonl()),
            (1, "not JSON".into()),
            (1, corrupt.to_jsonl()),
        ] {
            let (mut producer, mut worker) = setup(4096, 1);
            enqueue(&mut producer, 0, ordinal, &jsonl);
            let mut writer = MockWriter::new([]);
            let mut events = Events::default();
            assert_eq!(
                worker
                    .drive_with_sink(0, 0, &mut writer, &mut events)
                    .unwrap(),
                Step::Halted(HaltReason::DecodeFailure)
            );
            assert!(writer.requests.is_empty());
            assert_eq!(
                events.audits,
                vec![SelfAudit::Halted(HaltReason::DecodeFailure)]
            );
        }
    }

    #[test]
    fn local_failure_after_remote_persistence_is_fatal_without_ack_but_keeps_verified_state() {
        for fail_audit in [true, false] {
            let (mut producer, mut worker) = setup(4096, 1);
            enqueue(&mut producer, 0, 1, &committed().to_jsonl());
            let mut writer = MockWriter::new([Ok(state(1))]);
            let mut events = Events {
                fail_audit,
                fail_state: !fail_audit,
                ..Events::default()
            };
            match worker
                .drive_with_sink(0, 1234, &mut writer, &mut events)
                .unwrap_err()
            {
                WorkerError::LocalEvent {
                    source,
                    release_error,
                } => {
                    assert_eq!(source.kind(), io::ErrorKind::Other);
                    assert_eq!(release_error, None);
                }
                other => panic!("{other:?}"),
            }
            assert_eq!(worker.status().last_verified_state, Some(state(1)));
            assert_eq!(worker.status().last_verified_observed_ts_ns, Some(1234));
            assert_eq!(
                worker.status().last_result,
                LastResult::Fatal(FatalReason::LocalEventPersistence)
            );
            assert!(matches!(
                worker.drive_with_sink(u64::MAX, 0, &mut writer, &mut events),
                Err(WorkerError::Stopped(FatalReason::LocalEventPersistence))
            ));
            assert_eq!(writer.requests.len(), 1);
            // Test-only inspection bypasses the worker's permanent fatal latch:
            // the released batch still exists rather than having been acked.
            assert!(
                matches!(worker.batcher.poll(u64::MAX).unwrap(),Action::Dispatch(records) if records.len()==1)
            );
        }
    }

    #[test]
    fn retry_or_halt_local_audit_failure_is_fatal_without_state_publication() {
        for error in [
            ClientError::StatePersist(StateStoreError::Io),
            ClientError::Verification(VerifyError::Mismatch),
        ] {
            let (mut producer, mut worker) = setup(4096, 1);
            enqueue(&mut producer, 0, 1, &committed().to_jsonl());
            let mut writer = MockWriter::new([Err(error)]);
            let mut events = Events {
                fail_audit: true,
                ..Events::default()
            };
            assert!(matches!(
                worker.drive_with_sink(0, 0, &mut writer, &mut events),
                Err(WorkerError::LocalEvent {
                    release_error: None,
                    ..
                })
            ));
            assert!(worker.status().last_verified_state.is_none());
            assert!(events.states.is_empty());
            assert!(matches!(
                worker.drive_with_sink(u64::MAX, 0, &mut writer, &mut events),
                Err(WorkerError::Stopped(_))
            ));
            assert_eq!(writer.requests.len(), 1);
        }
    }

    #[test]
    fn overflow_audit_failure_stops_future_dispatch() {
        let (mut producer, mut worker) = setup(4096, 1);
        enqueue(&mut producer, 0, 1, &committed().to_jsonl());
        let mut events = Events {
            fail_audit: true,
            ..Events::default()
        };
        assert!(matches!(
            worker.report_overflow(0, 1, &mut events),
            Err(WorkerError::LocalEvent {
                release_error: None,
                ..
            })
        ));
        let mut writer = MockWriter::new([]);
        assert!(matches!(
            worker.drive_with_sink(0, 0, &mut writer, &mut events),
            Err(WorkerError::Stopped(_))
        ));
        assert!(writer.requests.is_empty());
        assert!(matches!(
            worker.report_overflow(60_000, 2, &mut events),
            Err(WorkerError::Stopped(_))
        ));
    }

    #[test]
    fn verified_boot_anchor_is_status_only_and_replacing_writer_is_rejected() {
        let (_, receiver) = handoff::channel(4096).unwrap();
        let mut worker = Worker::new(receiver, config(4096, 1), host(), 7);
        let mut writer = MockWriter::new([]);
        writer.anchor = Some(state(7));
        worker.bind_saved_state(writer.state()).unwrap();
        let mut events = Events::default();
        assert_eq!(
            worker
                .drive_with_sink(0, 1, &mut writer, &mut events)
                .unwrap(),
            Step::Idle
        );
        assert_eq!(worker.status().last_verified_state, Some(state(7)));
        assert_eq!(worker.status().last_verified_observed_ts_ns, None);
        assert!(events.states.is_empty());
        writer.anchor.as_mut().unwrap().tx_hash[0] ^= 1;
        assert!(matches!(
            worker.drive_with_sink(0, 1, &mut writer, &mut events),
            Err(WorkerError::WriterAnchorMismatch)
        ));
        assert_eq!(worker.status().last_verified_state, Some(state(7)));
        let (_, receiver) = handoff::channel(4096).unwrap();
        let mut worker = Worker::new(receiver, config(4096, 1), host(), 99);
        assert!(matches!(
            worker.bind_saved_state(writer.state()),
            Err(WorkerError::WriterAnchorMismatch)
        ));
        assert!(writer.requests.is_empty());
    }

    #[test]
    fn unbound_worker_reports_overflow_but_cannot_dispatch_and_binds_only_once() {
        let jsonl = committed().to_jsonl();
        let capacity = FRAME_BYTES + 8 + jsonl.len();
        let (mut producer, receiver) = handoff::channel(capacity).unwrap();
        let mut worker = Worker::new(receiver, config(capacity, 1), host(), 0);
        enqueue(&mut producer, 0, 1, &jsonl);
        enqueue(&mut producer, 1, 2, &jsonl);
        let mut writer = MockWriter::new([Ok(state(8))]);
        writer.anchor = Some(state(7));
        let mut events = Events::default();
        assert!(worker.report_overflow(1, 0, &mut events).unwrap());
        assert_eq!(events.audits, vec![SelfAudit::Overflow { dropped: 1 }]);
        assert!(matches!(
            worker.drive_with_sink(1, 1, &mut writer, &mut events),
            Err(WorkerError::NotBound)
        ));
        assert!(matches!(
            worker.resume_with_sink(&writer),
            Err(WorkerError::NotBound)
        ));
        assert!(writer.requests.is_empty());
        worker.bind_saved_state(writer.state()).unwrap();
        assert_eq!(worker.status().last_verified_state, Some(state(7)));
        assert!(matches!(
            worker.bind_saved_state(None),
            Err(WorkerError::AlreadyBound)
        ));
        assert_eq!(worker.status().last_verified_state, Some(state(7)));
        assert_eq!(
            worker
                .drive_with_sink(1, 2, &mut writer, &mut events)
                .unwrap(),
            Step::Sent {
                records: 1,
                tx_id: 8
            }
        );
        assert!(writer.requests[0][0].key.ends_with(b"/0000000000000002"));
    }

    #[test]
    fn explicit_reload_resumes_halt_or_backoff_without_replacing_resident_records() {
        for error in [
            ClientError::VerificationAt {
                stage: VerificationStage::Signature,
                error: VerifyError::BadSignature,
            },
            ClientError::Grpc {
                status: 16,
                class: RetryClass::HaltWithAudit,
                message: None,
            },
            ClientError::Transport(TransportError::Timeout),
        ] {
            let (mut producer, receiver) = handoff::channel(4096).unwrap();
            let mut worker = Worker::new(receiver, config(4096, 1), host(), 0);
            enqueue(&mut producer, 0, 5, &committed().to_jsonl());
            let mut writer = MockWriter::new([Err(error), Ok(state(8))]);
            writer.anchor = Some(state(7));
            worker.bind_saved_state(writer.state()).unwrap();
            let mut events = Events::default();
            worker
                .drive_with_sink(0, 1, &mut writer, &mut events)
                .unwrap();
            worker.reconfigure(config(4096, 1)).unwrap();
            assert!(!matches!(
                worker
                    .drive_with_sink(0, 1, &mut writer, &mut events)
                    .unwrap(),
                Step::Sent { .. }
            ));
            assert_eq!(writer.requests.len(), 1);
            worker.resume_with_sink(&writer).unwrap();
            assert_eq!(worker.status().last_result, LastResult::Pending);
            assert_eq!(worker.status().last_verified_state, Some(state(7)));
            assert_eq!(worker.status().last_verified_observed_ts_ns, None);
            assert_eq!(
                worker
                    .drive_with_sink(0, 2, &mut writer, &mut events)
                    .unwrap(),
                Step::Sent {
                    records: 1,
                    tx_id: 8
                }
            );
            assert_eq!(writer.requests[0], writer.requests[1]);
        }
    }

    #[test]
    fn slow_failed_rpc_gets_full_backoff_from_completion_not_dispatch() {
        let (mut producer, mut worker) = setup(4096, 1);
        enqueue(&mut producer, 0, 1, &committed().to_jsonl());
        let mut writer = MockWriter::new([
            Err(ClientError::Transport(TransportError::Timeout)),
            Ok(state(1)),
        ]);
        let mut events = Events::default();
        let mut times = [(0, 100), (500, 600)].into_iter();
        assert_eq!(
            worker
                .drive_with_clock(&mut writer, &mut events, || times.next().unwrap())
                .unwrap(),
            Step::Retry { code: -110 }
        );
        assert!(times.next().is_none());
        assert_eq!(
            worker
                .drive_with_sink(509, 609, &mut writer, &mut events)
                .unwrap(),
            Step::Idle
        );
        assert_eq!(writer.requests.len(), 1);
        assert_eq!(
            worker
                .drive_with_sink(510, 610, &mut writer, &mut events)
                .unwrap(),
            Step::Sent {
                records: 1,
                tx_id: 1
            }
        );
        assert_eq!(writer.requests[0], writer.requests[1]);
    }

    #[test]
    fn slow_success_is_timestamped_after_verified_save_and_idle_polls_sample_once() {
        let (mut producer, mut worker) = setup(4096, 1);
        let mut writer = MockWriter::new([Ok(state(1))]);
        let mut events = Events::default();
        let mut calls = 0;
        assert_eq!(
            worker
                .drive_with_clock(&mut writer, &mut events, || {
                    calls += 1;
                    (0, 1)
                })
                .unwrap(),
            Step::Idle
        );
        assert_eq!(calls, 1);
        enqueue(&mut producer, 0, 1, &committed().to_jsonl());
        let trace = writer.trace.clone();
        let mut times = [(0, 100), (500, 600)].into_iter();
        worker
            .drive_with_clock(&mut writer, &mut events, || {
                let time = times.next().unwrap();
                if time.0 == 500 {
                    assert_eq!(trace.borrow().as_slice(), ["write", "persist"]);
                }
                time
            })
            .unwrap();
        assert!(times.next().is_none());
        assert_eq!(worker.status().last_verified_observed_ts_ns, Some(600));
        assert_eq!(events.states, vec![(state(1), 600)]);
    }

    #[test]
    fn explicit_reload_rejects_any_saved_anchor_change_and_never_clears_fatal() {
        let mut altered = Vec::new();
        altered.push(None);
        altered.push(Some(state(8)));
        for field in 0..4 {
            let mut saved = state(7);
            match field {
                0 => saved.db.push('x'),
                1 => saved.tx_hash[0] ^= 1,
                2 => saved.public_key[0] ^= 1,
                _ => saved.signature[0] ^= 1,
            }
            altered.push(Some(saved));
        }
        for anchor in altered {
            let (_, receiver) = handoff::channel(4096).unwrap();
            let mut worker = Worker::new(receiver, config(4096, 1), host(), 0);
            worker.bind_saved_state(Some(&state(7))).unwrap();
            let mut writer = MockWriter::new([]);
            writer.anchor = anchor;
            assert!(matches!(
                worker.resume_with_sink(&writer),
                Err(WorkerError::WriterAnchorMismatch)
            ));
            assert_eq!(worker.status().last_verified_state, Some(state(7)));
            writer.anchor = Some(state(7));
            assert!(matches!(
                worker.resume_with_sink(&writer),
                Err(WorkerError::Stopped(FatalReason::WriterAnchorMismatch))
            ));
        }
        let (_, mut worker) = setup(4096, 1);
        let mut events = Events {
            fail_audit: true,
            ..Events::default()
        };
        assert!(worker.report_overflow(0, 1, &mut events).is_err());
        assert!(matches!(
            worker.resume_with_sink(&MockWriter::new([])),
            Err(WorkerError::Stopped(FatalReason::LocalEventPersistence))
        ));
    }

    #[test]
    fn detailed_failure_callback_retains_evidence_exactly_once_and_flush_failure_is_fatal() {
        #[derive(Default)]
        struct DetailedEvents {
            failures: Vec<ClientError>,
            fail: bool,
        }
        impl EventSink for DetailedEvents {
            fn self_audit(&mut self, _: SelfAudit) -> io::Result<()> {
                panic!("detailed failure must not also emit a generic self-audit")
            }
            fn client_failure(&mut self, error: &ClientError) -> io::Result<()> {
                self.failures.push(error.clone());
                if self.fail {
                    Err(io::Error::other("flush failed"))
                } else {
                    Ok(())
                }
            }
            fn persisted_state(&mut self, _: &PersistedState, _: u64) -> io::Result<()> {
                panic!("failure must not publish a saved state")
            }
        }
        for error in [
            ClientError::VerificationAt {
                stage: VerificationStage::Signature,
                error: VerifyError::PubkeyFingerprintMismatch,
            },
            ClientError::VerificationAt {
                stage: VerificationStage::Inclusion,
                error: VerifyError::Mismatch,
            },
            ClientError::VerificationAt {
                stage: VerificationStage::Consistency,
                error: VerifyError::Malformed,
            },
            ClientError::RollbackSuspected {
                local_tx_id: u64::MAX,
                remote_tx_id: 1,
            },
            ClientError::Wire(WireError::Truncated),
            ClientError::WireAt {
                error: WireError::VarintOverflow,
                byte_offset: 34,
            },
            ClientError::Grpc {
                status: 14,
                class: RetryClass::Retry,
                message: Some("unavailable".into()),
            },
        ] {
            for fail in [false, true] {
                let (mut producer, mut worker) = setup(4096, 1);
                enqueue(&mut producer, 0, 1, &committed().to_jsonl());
                let mut writer = MockWriter::new([Err(error.clone())]);
                let mut events = DetailedEvents {
                    fail,
                    ..DetailedEvents::default()
                };
                let result = worker.drive_with_sink(0, 0, &mut writer, &mut events);
                if fail {
                    assert!(matches!(
                        result,
                        Err(WorkerError::LocalEvent {
                            release_error: None,
                            ..
                        })
                    ));
                    assert!(matches!(
                        worker.resume_with_sink(&writer),
                        Err(WorkerError::Stopped(FatalReason::LocalEventPersistence))
                    ));
                } else {
                    result.unwrap();
                    worker
                        .drive_with_sink(0, 0, &mut writer, &mut events)
                        .unwrap();
                    // The failure released the outstanding ticket, but retained
                    // its original. Only an explicit reload clears the halt.
                    worker.resume_with_sink(&writer).unwrap();
                    assert!(matches!(
                        worker.batcher.poll(0).unwrap(),
                        Action::Dispatch(_)
                    ));
                }
                assert_eq!(events.failures, vec![error.clone()]);
                assert_eq!(writer.requests.len(), 1);
            }
        }
    }

    #[test]
    fn live_reconfiguration_preserves_pending_records_and_rejects_capacity_change() {
        let (mut producer, mut worker) = setup(4096, 2);
        enqueue(&mut producer, 0, 1, &committed().to_jsonl());
        let mut writer = MockWriter::new([Ok(state(1))]);
        let mut events = Events::default();
        assert_eq!(
            worker
                .drive_with_sink(0, 0, &mut writer, &mut events)
                .unwrap(),
            Step::Idle
        );
        assert!(worker.reconfigure(config(8192, 1)).is_err());
        worker.reconfigure(config(4096, 1)).unwrap();
        assert_eq!(
            worker
                .drive_with_sink(0, 0, &mut writer, &mut events)
                .unwrap(),
            Step::Sent {
                records: 1,
                tx_id: 1
            }
        );
    }

    /// Independent fixed signing pin recorded by the live fixture capture.
    pub(crate) fn fixture_pin() -> [u8; 32] {
        let hex = "aab0b0e203c967fe5f821c2e07207416159eacd8703d44cf666543800b42be4d";
        let mut pin = [0; 32];
        for (index, byte) in pin.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).unwrap();
        }
        pin
    }

    #[test]
    fn real_verified_writer_transport_failure_cannot_ack_worker_batch() {
        struct Transport {
            calls: usize,
        }
        impl GrpcTransport for Transport {
            fn unary_call(
                &mut self,
                rpc: &str,
                _: &[Header],
                _: &[u8],
            ) -> Result<UnaryResponse, TransportError> {
                self.calls += 1;
                // Startup, the failed write, then the saved state is
                // authenticated again before the write is repeated.
                if self.calls != 2 && self.calls != 4 {
                    assert_eq!(rpc, method::CURRENT_STATE);
                    let state = include_bytes!(
                        "../../../audit-export/tests/proof_vectors/state_v1_w0001.bin"
                    );
                    let mut body = vec![0];
                    body.extend_from_slice(&(state.len() as u32).to_be_bytes());
                    body.extend_from_slice(state);
                    Ok(UnaryResponse {
                        body,
                        ..UnaryResponse::default()
                    })
                } else {
                    assert_eq!(rpc, method::VERIFIABLE_SET);
                    Err(TransportError::Io)
                }
            }
        }
        struct Store;
        impl StateStore for Store {
            fn load(&self) -> Result<Option<PersistedState>, StateStoreError> {
                Ok(None)
            }
            fn save(&mut self, _: &PersistedState) -> Result<(), StateStoreError> {
                panic!("unverified response must not save")
            }
        }
        let mut transport = Transport { calls: 0 };
        let mut store = Store;
        let client = ImmudbClient::new(
            &mut transport,
            &mut store,
            "fixture-token".into(),
            "defaultdb".into(),
        );
        let mut writer = VerifiedWriter::open(client, fixture_pin()).unwrap();
        let (mut producer, receiver) = handoff::channel(4096).unwrap();
        let mut worker = Worker::new(receiver, config(4096, 1), host(), 0);
        worker.bind_initial_state(&writer).unwrap();
        enqueue(&mut producer, 0, 1, &committed().to_jsonl());
        let mut events = Events::default();
        assert_eq!(
            worker.drive_once(0, 1, &mut writer, &mut events).unwrap(),
            Step::Retry { code: -5 }
        );
        assert_eq!(writer.observed_tx_id(), 1);
        worker.resume_after_reload(&writer).unwrap();
        assert_eq!(
            worker.drive_once(0, 2, &mut writer, &mut events).unwrap(),
            Step::Retry { code: -5 }
        );
        assert!(writer.state().is_none());
        assert!(worker.status().last_verified_state.is_none());
        assert!(events.states.is_empty());
        drop(writer);
        assert_eq!(transport.calls, 4);
    }

    /// The production writer, reconnecting adapter and HTTP/2 transport over
    /// scripted connections: a server that drains the idle connection, then
    /// answers with trailers-only statuses, never halts export early, never
    /// acknowledges a record and always receives the same keys and values.
    #[test]
    fn drained_connection_and_trailers_only_statuses_keep_the_same_pending_batch() {
        use super::super::reconnect::ReconnectingTransport;
        use super::super::transport::tests::{
            canned_unary_response, headers_frame, written_frames,
        };
        use super::super::transport::{TlsGrpcTransport, TlsStreamLike};
        use smallaios_net::http2::frame::{build_goaway, FrameType};
        use std::io::{Cursor, Read, Write};

        struct Wire(Cursor<Vec<u8>>, Rc<RefCell<Vec<u8>>>);
        impl Read for Wire {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.0.read(buf)
            }
        }
        impl Write for Wire {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.1.borrow_mut().write(buf)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        impl TlsStreamLike for Wire {
            fn close(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        struct Store;
        impl StateStore for Store {
            fn load(&self) -> Result<Option<PersistedState>, StateStoreError> {
                Ok(None)
            }
            fn save(&mut self, _: &PersistedState) -> Result<(), StateStoreError> {
                panic!("nothing was verified")
            }
        }

        let head = include_bytes!("../../../audit-export/tests/proof_vectors/state_v1_w0001.bin");
        let mut current_state = vec![0];
        current_state.extend_from_slice(&(head.len() as u32).to_be_bytes());
        current_state.extend_from_slice(head);
        let head_reply = canned_unary_response(1, &current_state, "0");

        for (last, halt) in [
            (Some("16"), HaltReason::Unauthenticated),
            (Some("7"), HaltReason::Unauthenticated),
            (Some("0"), HaltReason::DecodeFailure),
            (None, HaltReason::DecodeFailure),
        ] {
            let mut drained = head_reply.clone();
            drained.extend(build_goaway(1, 0));
            let mut reconnected = head_reply.clone();
            reconnected.extend(headers_frame(3, Some("14"), true));
            reconnected.extend(headers_frame(5, last, true));
            let sent = [drained, reconnected].map(|inbound| (inbound, Rc::default()));
            let mut connections: VecDeque<_> = sent
                .iter()
                .map(|(inbound, log)| Wire(Cursor::new(inbound.clone()), Rc::clone(log)))
                .collect();
            let mut transport = ReconnectingTransport::new(move || {
                let wire = connections.pop_front().expect("one reconnect only");
                Ok(TlsGrpcTransport::new(wire, "localhost:3322"))
            });
            let mut store = Store;
            let client = ImmudbClient::new(
                &mut transport,
                &mut store,
                "fixture-token".into(),
                "defaultdb".into(),
            );
            let mut writer = VerifiedWriter::open(client, fixture_pin()).unwrap();
            let (mut producer, receiver) = handoff::channel(4096).unwrap();
            let mut worker = Worker::new(receiver, config(4096, 2), host(), 0);
            worker.bind_initial_state(&writer).unwrap();
            for ordinal in 1..=2 {
                enqueue(&mut producer, 0, ordinal, &committed().to_jsonl());
            }
            let mut events = Events::default();
            let mut drive = |now| worker.drive_once(now, 1, &mut writer, &mut events).unwrap();
            assert_eq!(drive(0), Step::Retry { code: -5 });
            assert_eq!(drive(9), Step::Idle);
            assert_eq!(drive(10), Step::Retry { code: 14 });
            assert_eq!(drive(29), Step::Idle);
            assert_eq!(drive(30), Step::Halted(halt.clone()));
            assert!(events.states.is_empty());
            assert_eq!(worker.status().last_acked_ordinal, None);
            // Both records are still pending behind the halt.
            worker.resume_after_reload(&writer).unwrap();
            let Action::Dispatch(pending) = worker.batcher.poll(30).unwrap() else {
                panic!("the batch must still be pending");
            };
            assert_eq!(pending.len(), 2);

            let requests = |index: usize| -> Vec<(u32, Vec<u8>)> {
                written_frames(&sent[index].1.borrow())
                    .into_iter()
                    .filter(|(header, _)| header.frame_type == FrameType::Data)
                    .map(|(header, payload)| (header.stream_id, payload))
                    .collect()
            };
            let (first, second) = (requests(0), requests(1));
            let batch = &first[1].1;
            assert!(batch.windows(6).any(|window| window == b"audit/"));
            // The new connection authenticates the head before any record.
            let head_request = (1, vec![0; 5]);
            assert_eq!(first, [head_request.clone(), (3, batch.clone())]);
            assert_eq!(
                second,
                [head_request, (3, batch.clone()), (5, batch.clone())]
            );
        }
    }

    #[test]
    fn ten_thousand_maximum_records_split_into_fifo_wire_safe_chunks_with_stable_retry() {
        use smallaios_audit_export::handoff::MAX_PAYLOAD_BYTES;
        use smallaios_audit_export::immudb::{
            schema::{SetRequest, VerifiableSetRequest},
            MAX_GRPC_MESSAGE_BYTES,
        };
        let mut record = committed();
        record.ts_ns = u64::MAX;
        record.signature = vec![0xab; 512];
        record
            .who
            .push_str(&"x".repeat(4096 - record.to_jsonl().len()));
        record.hash =
            *smallaios_security::crypto::sha3::sha3_256(&serialize_for_hash(&record)).as_bytes();
        let jsonl = record.to_jsonl();
        assert_eq!(jsonl.len(), 4096);
        let total = 10_000;
        let (mut producer, mut worker) =
            setup(total * (FRAME_BYTES + MAX_PAYLOAD_BYTES), total as u32);
        for ordinal in 1..=total {
            enqueue(&mut producer, 0, ordinal as u64, &jsonl);
        }
        let per_chunk =
            envelope::RECORD_WIRE_BUDGET / (MAX_PAYLOAD_BYTES + envelope::RECORD_WIRE_OVERHEAD);
        let chunks = total.div_ceil(per_chunk);
        let mut replies = vec![Err(ClientError::Transport(TransportError::Timeout))];
        replies.extend((1..=chunks).map(|index| Ok(state(index as u64))));
        let mut writer = MockWriter::new(replies);
        let mut events = Events::default();
        assert_eq!(
            worker
                .drive_with_sink(0, 1, &mut writer, &mut events)
                .unwrap(),
            Step::Retry { code: -110 }
        );
        let mut sent = 0;
        for index in 0..chunks {
            // All full chunks dispatch from the byte threshold before the
            // timer. Only the final short tail waits a full interval after
            // the previous dispatch at 10.
            let now = if index + 1 == chunks { 110 } else { 10 };
            match worker
                .drive_with_sink(now, 2, &mut writer, &mut events)
                .unwrap()
            {
                Step::Sent { records, .. } => sent += records,
                other => panic!("unexpected split result: {other:?}"),
            }
        }
        assert_eq!(sent, total);
        assert_eq!(writer.requests.len(), chunks + 1);
        assert_eq!(writer.requests[0], writer.requests[1]);
        let mut next = 1;
        for request in &writer.requests[1..] {
            assert!(request.len() <= per_chunk);
            for kv in request {
                assert!(kv.key.ends_with(format!("/{next:016x}").as_bytes()));
                next += 1;
            }
            let framed = 5 + VerifiableSetRequest {
                set_request: SetRequest {
                    kvs: request.clone(),
                    no_wait: false,
                },
                prove_since_tx: u64::MAX,
            }
            .encode()
            .len();
            assert!(framed <= MAX_GRPC_MESSAGE_BYTES);
        }
        assert_eq!(next, total + 1);
        assert_eq!(
            worker
                .drive_with_sink(110, 3, &mut writer, &mut events)
                .unwrap(),
            Step::Idle
        );
    }

    #[test]
    fn ten_thousand_small_records_never_exceed_entry_cap() {
        use smallaios_audit_export::immudb::MAX_TX_ENTRIES_PER_REQUEST;
        let jsonl = committed().to_jsonl();
        let total = 10_000;
        let (mut producer, mut worker) =
            setup(total * (FRAME_BYTES + 8 + jsonl.len()), total as u32);
        for ordinal in 1..=total {
            enqueue(&mut producer, 0, ordinal as u64, &jsonl);
        }
        // Small records stay far inside the 4 MiB wire budget, so neither
        // the byte budget nor batch_size but the entry cap cuts each request.
        assert!(
            MAX_TX_ENTRIES_PER_REQUEST * (8 + jsonl.len() + envelope::RECORD_WIRE_OVERHEAD)
                < envelope::RECORD_WIRE_BUDGET
        );
        let chunks = total.div_ceil(MAX_TX_ENTRIES_PER_REQUEST);
        let mut replies = vec![Err(ClientError::Transport(TransportError::Timeout))];
        replies.extend((1..=chunks).map(|index| Ok(state(index as u64))));
        let mut writer = MockWriter::new(replies);
        let mut events = Events::default();
        assert_eq!(
            worker
                .drive_with_sink(0, 1, &mut writer, &mut events)
                .unwrap(),
            Step::Retry { code: -110 }
        );
        let mut sizes = Vec::new();
        for index in 0..chunks {
            // Every full request is due from the cap alone, before the
            // interval timer; only the short tail waits for the timer, which
            // runs from the previous dispatch at 10.
            let now = if index + 1 == chunks { 110 } else { 10 };
            match worker
                .drive_with_sink(now, 2, &mut writer, &mut events)
                .unwrap()
            {
                Step::Sent { records, .. } => sizes.push(records),
                other => panic!("unexpected capped result: {other:?}"),
            }
        }
        let mut expected = vec![MAX_TX_ENTRIES_PER_REQUEST; chunks - 1];
        expected.push(total - (chunks - 1) * MAX_TX_ENTRIES_PER_REQUEST);
        assert_eq!(sizes, expected); // nine of 1,024, then 784
        assert_eq!(writer.requests.len(), chunks + 1);
        assert_eq!(writer.requests[0], writer.requests[1]); // retry identity
        assert!(writer
            .requests
            .iter()
            .all(|request| request.len() <= MAX_TX_ENTRIES_PER_REQUEST));
        let mut next = 1;
        for request in &writer.requests[1..] {
            for kv in request {
                assert!(kv.key.ends_with(format!("/{next:016x}").as_bytes()));
                next += 1;
            }
        }
        assert_eq!(next, total + 1);
        assert_eq!(
            worker
                .drive_with_sink(110, 3, &mut writer, &mut events)
                .unwrap(),
            Step::Idle
        );
    }
}
