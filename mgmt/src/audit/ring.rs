// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Fixed 16 MiB in-memory audit [`Ring`] — 4 KiB × 4096 records.
//!
//! Spec:
//! `openspec/changes/management-login-v1/specs/mgmt-audit-log/spec.md`
//! Requirement "In-memory ring with periodic flush".
//!
//! ## Geometry
//!
//! - 4096 record slots (`AUDIT_RING_CAPACITY`).
//! - Each slot is budgeted for 4 KiB of serialized JSONL — the spec's
//!   per-record budget. The Rust `AuditRecord` struct is heap-backed
//!   so the in-memory storage cost is dominated by the strings, not
//!   by a flat byte buffer; the budget is enforced by truncating
//!   over-budget records before append.
//! - Total in-memory budget: `AUDIT_RING_BYTES = 16 MiB`.
//!
//! ## Lifecycle
//!
//! 1. Caller invokes [`Ring::append`] with a partially-populated
//!    [`AuditRecord`] (`prev_hash` and `hash` are computed inside).
//! 2. Ring: chains, hashes, and submits the JSONL to the
//!    [`super::flusher::Flusher`] (immediate flush for auth events,
//!    otherwise marks dirty).
//! 3. After successful JSONL acceptance, the ring commits in memory and
//!    notifies its optional [`CommittedRecordSubscriber`].
//! 4. Caller may invoke [`Ring::tick`] periodically (e.g. once per
//!    second from the kernel scheduler) to flush dirty data.
//!
//! ## Crash-safety
//!
//! The chain head is stored alongside the ring's tail pointer in
//! `Ring`'s in-memory state. On reboot, the JSONL file on disk is
//! the source of truth — replaying it reconstructs the chain head.
//! The ring itself is volatile by design (see spec — the on-disk
//! file is the durable record).

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use super::chain::{compute_hash, ChainHead, EMPTY_CHAIN_HEAD};
use super::checkpoint::{CheckpointSigner, NoopSigner};
use super::denial::DenialRateLimiter;
use super::flusher::{Flusher, FlusherError, MemoryFlusher};
use super::record::{AuditAction, AuditRecord};

/// Ring capacity — 4096 record slots per spec (4 KiB × 4096 = 16 MiB
/// per-record budget × slot count).
pub const AUDIT_RING_CAPACITY: usize = 4096;

/// Per-record budget — 4 KiB of serialized JSONL.
pub const AUDIT_RING_RECORD_BUDGET_BYTES: usize = 4 * 1024;

/// Total in-memory ring budget — 16 MiB.
pub const AUDIT_RING_BYTES: usize = AUDIT_RING_CAPACITY * AUDIT_RING_RECORD_BUDGET_BYTES;

/// Optional producer-side observer of newly committed audit records.
///
/// Implementations MUST use a nonblocking enqueue path: no waiting for space,
/// locks, disk, network, or a consumer. A full or unavailable subscriber buffer
/// must return promptly and account for its own dropped records. The callback
/// must not append recursively to this ring.
///
/// The borrowed record already contains its final chain hashes and signature.
/// `canonical_jsonl` borrows the exact serializer buffer accepted by the JSONL
/// flusher, without its flusher-owned newline terminator. Neither argument may
/// be retained past the callback; subscribers copy into their bounded buffer
/// if they accept the record. The ring never renders a second subscriber copy.
/// JSONL acceptance and the local in-memory commit precede this callback; a
/// rejected enqueue cannot roll either back. Boot-history restoration never
/// invokes subscribers. This hook does not itself provide a lock-free queue;
/// the installed implementation is responsible for that guarantee.
pub trait CommittedRecordSubscriber: Send + core::any::Any {
    /// Attempt to enqueue a committed record, returning whether it was accepted.
    /// The ring deliberately ignores `false`; subscriber failures must never
    /// turn a successful local audit commit into an append error.
    /// `ordinal` is the one-based, non-wrapping committed-record count. Boot
    /// replay restores this count before any new subscriber is attached.
    fn try_enqueue(&mut self, record: &AuditRecord, canonical_jsonl: &[u8], ordinal: u64) -> bool;
}

/// Ring-level errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RingError {
    /// The flusher rejected the JSONL line.
    Flush(FlusherError),
    /// The record exceeds [`AUDIT_RING_RECORD_BUDGET_BYTES`] after
    /// truncation. Indicates a programmer error — every spec-allowed
    /// `before` / `after` payload fits within 4 KiB.
    OverBudget,
    /// A boot-time replay record did not continue the verified hash chain.
    InvalidHistory,
    /// No further unique u64 audit ordinal can be assigned.
    CountExhausted,
}

impl fmt::Display for RingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Flush(e) => write!(f, "audit flush failed: {}", e),
            Self::OverBudget => f.write_str("audit record exceeds 4 KiB budget"),
            Self::InvalidHistory => f.write_str("audit history hash-chain mismatch"),
            Self::CountExhausted => f.write_str("audit record ordinal exhausted"),
        }
    }
}

/// Cooperatively-driven audit ring. Holds the in-memory record buffer,
/// the chain head, the rate limiter, the flusher, and (when enabled)
/// the signed-checkpoint signer.
pub struct Ring<F = MemoryFlusher, S = NoopSigner>
where
    F: Flusher,
    S: CheckpointSigner,
{
    /// Bounded ring of committed records. `VecDeque` lets us
    /// `pop_front` the oldest when the capacity is hit. Each element
    /// is the in-memory mirror of a record that was already appended
    /// to the on-disk JSONL.
    records: VecDeque<AuditRecord>,
    /// Latest chain head — SHA-3-256 of the most recently committed
    /// record. `EMPTY_CHAIN_HEAD` until the first `append`.
    chain_head: ChainHead,
    /// Monotonic count restored by complete boot-history replay. Further
    /// commits fail closed at u64::MAX rather than reusing an ordinal.
    record_count: u64,
    /// Pending flush flag — set on every commit, cleared by `tick`.
    /// Auth events bypass the timer and flush immediately.
    dirty: bool,
    /// Rate-limited denial coalesce buffer.
    denial: DenialRateLimiter,
    /// Pluggable flush sink.
    flusher: F,
    /// Pluggable checkpoint signer.
    signer: S,
    /// Spec-controlled signed-checkpoint cadence. `0` disables
    /// signed checkpoints regardless of [`Self::signer`].
    checkpoint_interval: u32,
    /// Absent unless an exporter explicitly registers. The disabled path does
    /// not allocate a subscriber, clone records, or invoke a callback.
    subscriber: Option<Box<dyn CommittedRecordSubscriber>>,
}

impl<F, S> fmt::Debug for Ring<F, S>
where
    F: Flusher,
    S: CheckpointSigner,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ring")
            .field("record_count", &self.record_count)
            .field("dirty", &self.dirty)
            .field("checkpoint_interval", &self.checkpoint_interval)
            .field("chain_head_prefix", &&self.chain_head[..4])
            .finish()
    }
}

impl Ring<MemoryFlusher, NoopSigner> {
    /// Build a ring backed by an in-memory flusher and no signed
    /// checkpoints. Used by every unit test that doesn't need to
    /// exercise the disk side.
    pub fn in_memory() -> Self {
        Self::new(MemoryFlusher::new(), NoopSigner, 0)
    }
}

impl<F, S> Ring<F, S>
where
    F: Flusher,
    S: CheckpointSigner,
{
    /// Construct a ring from its three pluggable parts.
    pub fn new(flusher: F, signer: S, checkpoint_interval: u32) -> Self {
        Self {
            records: VecDeque::with_capacity(AUDIT_RING_CAPACITY),
            chain_head: EMPTY_CHAIN_HEAD,
            record_count: 0,
            dirty: false,
            denial: DenialRateLimiter::new(),
            flusher,
            signer,
            checkpoint_interval,
            subscriber: None,
        }
    }

    /// Install an observer for future commits, returning any replaced observer.
    /// Existing records are not replayed. Call only after the subscriber's
    /// nonblocking buffer and consumer lifecycle have been initialized.
    pub fn set_subscriber(
        &mut self,
        subscriber: Box<dyn CommittedRecordSubscriber>,
    ) -> Option<Box<dyn CommittedRecordSubscriber>> {
        self.subscriber.replace(subscriber)
    }

    /// Detach the observer, restoring the default path with no callback or
    /// record copies. Ownership is returned for caller-controlled shutdown.
    pub fn remove_subscriber(&mut self) -> Option<Box<dyn CommittedRecordSubscriber>> {
        self.subscriber.take()
    }

    /// Mutably access the installed concrete observer during serialized
    /// management updates. No downcast or extra work occurs on append.
    pub fn subscriber_mut<T: CommittedRecordSubscriber>(&mut self) -> Option<&mut T> {
        let subscriber: &mut dyn core::any::Any = self.subscriber.as_deref_mut()?;
        subscriber.downcast_mut()
    }

    /// Number of records currently held in memory.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// `true` iff no record has ever been appended to this ring.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Latest SHA-3-256 chain head.
    pub fn chain_head(&self) -> ChainHead {
        self.chain_head
    }

    /// Cumulative count of committed records (never decreases on
    /// rollover — stays in u64 long enough for any realistic uptime).
    pub fn record_count(&self) -> u64 {
        self.record_count
    }

    /// Borrow the most recent in-memory record, if any. The ring is
    /// FIFO so `back()` is the most recent.
    pub fn latest(&self) -> Option<&AuditRecord> {
        self.records.back()
    }

    /// Borrow every in-memory record in chronological order.
    pub fn snapshot(&self) -> Vec<&AuditRecord> {
        self.records.iter().collect()
    }

    /// Borrow the flusher.
    pub fn flusher(&self) -> &F {
        &self.flusher
    }

    /// Mutably borrow the flusher (for tests).
    pub fn flusher_mut(&mut self) -> &mut F {
        &mut self.flusher
    }

    /// Borrow the signer.
    pub fn signer(&self) -> &S {
        &self.signer
    }

    /// Update the signed-checkpoint interval. `0` disables signed
    /// checkpoints regardless of the signer's capability.
    pub fn set_checkpoint_interval(&mut self, interval: u32) {
        self.checkpoint_interval = interval;
    }

    /// Append a record. Computes `prev_hash` + `hash`, places into
    /// the ring, immediately flushes if the action is an auth event,
    /// otherwise marks the ring dirty for the next [`Self::tick`].
    ///
    /// Denials are routed through the rate limiter — excess denials
    /// are coalesced into a `DENY_BURST` record on the next denial
    /// from the same user that crosses the rate-limit window.
    pub fn append(&mut self, mut record: AuditRecord) -> Result<ChainHead, RingError> {
        // Denial path: the rate limiter may swallow the original
        // record and emit a coalesced `DENY_BURST` instead.
        if record.action.is_denial() {
            return self.append_denial(record);
        }
        record.prev_hash = self.chain_head;
        record.hash = compute_hash(&record);
        let canonical_jsonl = self.flush_record(&record)?;
        let head = record.hash;
        self.commit_new_record(record, canonical_jsonl)?;
        // Optional signed checkpoint at the configured interval.
        self.maybe_emit_checkpoint()?;
        Ok(head)
    }

    /// Continue a chain whose earlier records are in rotated-out files: the
    /// next record must link to `head` and becomes number `count + 1`. Only an
    /// untouched ring can be seeded, and only with a chain that has begun. The
    /// caller vouches for both values; [`Self::restore_record`] then checks the
    /// first record against them.
    pub fn resume_from(&mut self, head: ChainHead, count: u64) -> Result<(), RingError> {
        if self.record_count != 0 || count == 0 || head == EMPTY_CHAIN_HEAD {
            return Err(RingError::InvalidHistory);
        }
        self.chain_head = head;
        self.record_count = count;
        Ok(())
    }

    /// Restore one already-persisted record during exclusive startup replay.
    /// Verifies both links and contents, retains the bounded in-memory tail,
    /// and does not write a duplicate JSONL entry, generate checkpoints, or
    /// notify subscribers, even if an observer was already installed.
    pub fn restore_record(&mut self, record: AuditRecord) -> Result<(), RingError> {
        if record.to_jsonl().len() > AUDIT_RING_RECORD_BUDGET_BYTES {
            return Err(RingError::OverBudget);
        }
        if record.prev_hash != self.chain_head || compute_hash(&record) != record.hash {
            return Err(RingError::InvalidHistory);
        }
        self.commit_in_memory(record)
    }

    /// Append a denial record. Rate-limit governs whether to record
    /// the original `DENY:<syscall>` form, drop it, or emit a
    /// coalesced `DENY_BURST`.
    fn append_denial(&mut self, record: AuditRecord) -> Result<ChainHead, RingError> {
        // Burst records bypass the rate limiter and pass through.
        if matches!(record.action, AuditAction::DenyBurst { .. }) {
            return self.append_uncoalesced(record);
        }
        let user = record.who.clone();
        let syscall = match &record.action {
            AuditAction::Deny(s) => s.clone(),
            _ => unreachable!("guarded by is_denial()"),
        };
        let now_ns = record.ts_ns;
        match self.denial.observe(&user, now_ns) {
            super::denial::DenialDecision::Allow => self.append_uncoalesced(record),
            super::denial::DenialDecision::Drop => {
                // Excess denial — recorded as part of the eventual
                // burst record. No on-chain entry.
                let _ = syscall;
                Ok(self.chain_head)
            }
            super::denial::DenialDecision::FlushBurst { count } => {
                // Emit the coalesced burst record first, then the
                // current denial individually so the chain reflects
                // the fact that the rate limiter window reset.
                let burst = AuditRecord {
                    ts_ns: now_ns,
                    who: user,
                    surface: record.surface,
                    action: AuditAction::DenyBurst { count },
                    before: super::record::JsonValue::Null,
                    after: super::record::JsonValue::Null,
                    code: -1,
                    prev_hash: EMPTY_CHAIN_HEAD,
                    hash: EMPTY_CHAIN_HEAD,
                    signature: Vec::new(),
                };
                let _ = self.append_uncoalesced(burst)?;
                self.append_uncoalesced(record)
            }
        }
    }

    /// Direct path used by both regular records and denial records
    /// that bypass the rate limiter.
    fn append_uncoalesced(&mut self, mut record: AuditRecord) -> Result<ChainHead, RingError> {
        record.prev_hash = self.chain_head;
        record.hash = compute_hash(&record);
        let canonical_jsonl = self.flush_record(&record)?;
        let head = record.hash;
        self.commit_new_record(record, canonical_jsonl)?;
        self.maybe_emit_checkpoint()?;
        Ok(head)
    }

    fn commit_in_memory(&mut self, record: AuditRecord) -> Result<(), RingError> {
        let next = self
            .record_count
            .checked_add(1)
            .ok_or(RingError::CountExhausted)?;
        self.chain_head = record.hash;
        self.record_count = next;
        if self.records.len() == AUDIT_RING_CAPACITY {
            // Drop oldest in-memory mirror. The on-disk JSONL still
            // holds it.
            let _ = self.records.pop_front();
        }
        self.records.push_back(record);
        Ok(())
    }

    /// Complete a newly flushed record before publishing its immutable view.
    /// Replay uses `commit_in_memory` directly and never enters this path.
    fn commit_new_record(
        &mut self,
        record: AuditRecord,
        canonical_jsonl: String,
    ) -> Result<(), RingError> {
        self.commit_in_memory(record)?;
        if let Some(subscriber) = self.subscriber.as_mut() {
            // commit_in_memory always retains the just-appended record.
            if let Some(record) = self.records.back() {
                let _ =
                    subscriber.try_enqueue(record, canonical_jsonl.as_bytes(), self.record_count);
            }
        }
        Ok(())
    }

    fn flush_record(&mut self, record: &AuditRecord) -> Result<String, RingError> {
        if self.record_count == u64::MAX {
            return Err(RingError::CountExhausted);
        }
        let line = record.to_jsonl();
        if line.len() > AUDIT_RING_RECORD_BUDGET_BYTES {
            return Err(RingError::OverBudget);
        }
        let immediate = record.action.is_auth_event();
        self.flusher
            .write_line(&line, immediate)
            .map_err(RingError::Flush)?;
        if !immediate {
            self.dirty = true;
        } else {
            // Auth events flush synchronously — clear the dirty flag.
            self.dirty = false;
        }
        Ok(line)
    }

    /// Cooperative tick — invoked by the scheduler ~once per second.
    /// Flushes any dirty data to the underlying [`Flusher`].
    pub fn tick(&mut self) -> Result<(), RingError> {
        if self.dirty {
            self.flusher.flush().map_err(RingError::Flush)?;
            self.dirty = false;
        }
        Ok(())
    }

    /// Force a flush right now (used by integration tests + the
    /// shutdown path).
    pub fn flush_now(&mut self) -> Result<(), RingError> {
        self.flusher.flush().map_err(RingError::Flush)?;
        self.dirty = false;
        Ok(())
    }

    /// Read the chain head as a hex string — convenience for the
    /// `audit_fingerprint` telemetry source.
    pub fn chain_head_hex(&self) -> String {
        super::record::fingerprint_hex(&self.chain_head)
    }

    /// Append a denial record by syscall name + identity. Convenience
    /// over [`Self::append`] that builds the `AuditAction::Deny`
    /// record on behalf of the caller.
    pub fn append_denial_event(
        &mut self,
        ts_ns: u64,
        who: String,
        surface: super::record::AuditSurface,
        syscall: &str,
    ) -> Result<ChainHead, RingError> {
        let record = AuditRecord {
            ts_ns,
            who,
            surface,
            action: AuditAction::Deny(alloc::string::ToString::to_string(syscall)),
            before: super::record::JsonValue::Null,
            after: super::record::JsonValue::Null,
            code: -1,
            prev_hash: EMPTY_CHAIN_HEAD,
            hash: EMPTY_CHAIN_HEAD,
            signature: Vec::new(),
        };
        self.append(record)
    }

    fn maybe_emit_checkpoint(&mut self) -> Result<(), RingError> {
        if self.checkpoint_interval == 0 {
            return Ok(());
        }
        let interval = self.checkpoint_interval as u64;
        if self.record_count > 0 && self.record_count.is_multiple_of(interval) {
            // Without a signature there is no checkpoint. The record that
            // triggered this one is already committed, so a missing signer
            // is no error here: `config::validate` refuses that setup
            // before a ring is built.
            let signature = match self.signer.sign(&self.chain_head) {
                Ok(s) => s,
                Err(_) => return Ok(()),
            };
            if signature.is_empty() {
                return Ok(());
            }
            let now = self
                .latest()
                .map(|r| r.ts_ns)
                .unwrap_or(0)
                .saturating_add(1);
            let prev = self.chain_head;
            let mut cp = AuditRecord {
                ts_ns: now,
                who: alloc::string::String::from("kernel"),
                surface: super::record::AuditSurface::Kernel,
                action: AuditAction::Checkpoint,
                before: super::record::JsonValue::Null,
                after: super::record::JsonValue::Null,
                code: 0,
                prev_hash: prev,
                hash: EMPTY_CHAIN_HEAD,
                signature,
            };
            cp.hash = compute_hash(&cp);
            let canonical_jsonl = self.flush_record(&cp)?;
            self.commit_new_record(cp, canonical_jsonl)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::audit_test_vectors as fixtures;
    use super::super::record::{AuditAction, AuditSurface, JsonValue};
    use super::*;
    use alloc::sync::Arc;
    use core::sync::atomic::{AtomicUsize, Ordering};

    struct ProbeSubscriber {
        calls: Arc<AtomicUsize>,
        expected_actions: Vec<AuditAction>,
        expected_records: Option<Vec<AuditRecord>>,
        previous_hash: ChainHead,
        accepted: bool,
        writes: Option<Arc<AcceptedLine>>,
    }

    impl CommittedRecordSubscriber for ProbeSubscriber {
        fn try_enqueue(
            &mut self,
            record: &AuditRecord,
            canonical_jsonl: &[u8],
            ordinal: u64,
        ) -> bool {
            assert!(ordinal > 0);
            let index = self.calls.fetch_add(1, Ordering::SeqCst);
            assert_eq!(record.action, self.expected_actions[index]);
            assert_eq!(record.prev_hash, self.previous_hash);
            assert_eq!(record.hash, compute_hash(record));
            assert_ne!(record.hash, EMPTY_CHAIN_HEAD);
            assert_eq!(canonical_jsonl, record.to_jsonl().as_bytes());
            if let Some(records) = &self.expected_records {
                assert_eq!(record, &records[index]);
            }
            if let Some(writes) = &self.writes {
                // A callback must never precede its successful JSONL write.
                assert_eq!(writes.count.load(Ordering::SeqCst), index + 1);
                // The callback sees the same accepted buffer, not a second
                // serializer result or a heap copy made for the subscriber.
                assert_eq!(
                    canonical_jsonl.as_ptr() as usize,
                    writes.address.load(Ordering::SeqCst)
                );
                assert_eq!(canonical_jsonl.len(), writes.length.load(Ordering::SeqCst));
            }
            self.previous_hash = record.hash;
            self.accepted
        }
    }

    fn probe(actions: Vec<AuditAction>) -> (ProbeSubscriber, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        (
            ProbeSubscriber {
                calls: Arc::clone(&calls),
                expected_actions: actions,
                expected_records: None,
                previous_hash: EMPTY_CHAIN_HEAD,
                accepted: true,
                writes: None,
            },
            calls,
        )
    }

    #[derive(Default)]
    struct AcceptedLine {
        count: AtomicUsize,
        address: AtomicUsize,
        length: AtomicUsize,
    }

    #[derive(Default)]
    struct OrderedFlusher {
        inner: MemoryFlusher,
        writes: Arc<AcceptedLine>,
        fail_at: Option<usize>,
    }

    impl Flusher for OrderedFlusher {
        fn write_line(&mut self, line: &str, immediate: bool) -> Result<(), FlusherError> {
            let next = self.writes.count.load(Ordering::SeqCst) + 1;
            if self.fail_at == Some(next) {
                return Err(FlusherError::Io("injected write failure"));
            }
            self.inner.write_line(line, immediate)?;
            self.writes
                .address
                .store(line.as_ptr() as usize, Ordering::SeqCst);
            self.writes.length.store(line.len(), Ordering::SeqCst);
            self.writes.count.store(next, Ordering::SeqCst);
            Ok(())
        }

        fn flush(&mut self) -> Result<(), FlusherError> {
            self.inner.flush()
        }
    }

    struct TestSigner;

    impl CheckpointSigner for TestSigner {
        fn sign(
            &self,
            _chain_head: &ChainHead,
        ) -> Result<Vec<u8>, super::super::checkpoint::CheckpointError> {
            Ok(vec![0xa5; 8])
        }
    }

    struct EmptySigner;

    impl CheckpointSigner for EmptySigner {
        fn sign(
            &self,
            _chain_head: &ChainHead,
        ) -> Result<Vec<u8>, super::super::checkpoint::CheckpointError> {
            Ok(Vec::new())
        }
    }

    fn records_with<S: CheckpointSigner>(signer: S) -> Vec<AuditAction> {
        let mut r = Ring::new(MemoryFlusher::new(), signer, 1);
        for _ in 0..3 {
            r.append(fixtures::sample_login_record()).unwrap();
        }
        assert_eq!(r.flusher().written_lines().len(), r.record_count() as usize);
        r.snapshot()
            .iter()
            .map(|record| record.action.clone())
            .collect()
    }

    #[test]
    fn no_checkpoint_without_a_signature() {
        let login = fixtures::sample_login_record().action;
        let only_logins = vec![login.clone(); 3];
        assert_eq!(records_with(NoopSigner), only_logins);
        assert_eq!(records_with(EmptySigner), only_logins);
        assert!(records_with(TestSigner).contains(&AuditAction::Checkpoint));
    }

    #[test]
    fn subscriber_disabled_by_default_and_removal_is_idempotent() {
        let mut r = Ring::in_memory();
        assert!(r.subscriber.is_none());
        assert!(r.remove_subscriber().is_none());
        r.append(fixtures::sample_login_record()).unwrap();
        assert!(r.subscriber.is_none());
        assert_eq!(r.flusher().written_lines().len(), 1);
    }

    #[test]
    fn subscriber_receives_exact_hashed_records_after_jsonl_acceptance() {
        let login = fixtures::sample_login_record();
        let config = fixtures::sample_config_write_record();
        let mut expected_login = login.clone();
        expected_login.prev_hash = EMPTY_CHAIN_HEAD;
        expected_login.hash = compute_hash(&expected_login);
        let mut expected_config = config.clone();
        expected_config.prev_hash = expected_login.hash;
        expected_config.hash = compute_hash(&expected_config);
        let flusher = OrderedFlusher::default();
        let (mut observer, calls) = probe(vec![login.action.clone(), config.action.clone()]);
        observer.expected_records = Some(vec![expected_login, expected_config]);
        observer.writes = Some(Arc::clone(&flusher.writes));
        let mut r = Ring::new(flusher, NoopSigner, 0);
        assert!(r.set_subscriber(Box::new(observer)).is_none());
        r.append(login).unwrap();
        r.append(config).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(r.record_count(), 2);
        r.tick().unwrap();
        r.flush_now().unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2, "flushes do not republish");
    }

    #[test]
    fn subscriber_preserves_accepted_jsonl_escaping_and_utf8_bytes() {
        let mut record = fixtures::sample_config_write_record();
        record.before = JsonValue::String("quoted \"value\"\\with\nnewlines\r\tand café".into());
        record.after = JsonValue::Array(vec![
            JsonValue::Null,
            JsonValue::Bool(true),
            JsonValue::UInt(u64::MAX),
        ]);
        let flusher = OrderedFlusher::default();
        let (mut observer, calls) = probe(vec![record.action.clone()]);
        observer.writes = Some(Arc::clone(&flusher.writes));
        let mut r = Ring::new(flusher, NoopSigner, 0);
        r.set_subscriber(Box::new(observer));
        r.append(record).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            r.flusher().inner.written_lines()[0],
            r.latest().unwrap().to_jsonl()
        );
    }

    #[test]
    fn subscriber_sees_denials_and_coalesced_bursts_exactly_once() {
        let deny = AuditAction::Deny("system_power".into());
        let mut actions = vec![deny.clone(); 10];
        actions.extend([AuditAction::DenyBurst { count: 10 }, deny]);
        actions.push(AuditAction::DenyBurst { count: 7 });
        let (observer, calls) = probe(actions);
        let mut r = Ring::in_memory();
        r.set_subscriber(Box::new(observer));
        for offset in 0..20 {
            r.append_denial_event(
                1_000_000_000 + offset,
                "op:alice@zenoh".into(),
                AuditSurface::Zenoh,
                "system_power",
            )
            .unwrap();
        }
        assert_eq!(calls.load(Ordering::SeqCst), 10);
        r.append_denial_event(
            2_000_000_000,
            "op:alice@zenoh".into(),
            AuditSurface::Zenoh,
            "system_power",
        )
        .unwrap();
        let mut explicit_burst = fixtures::sample_config_write_record();
        explicit_burst.action = AuditAction::DenyBurst { count: 7 };
        r.append(explicit_burst).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 13);
        assert_eq!(r.record_count(), 13);
        assert_eq!(r.flusher().written_lines().len(), 13);
    }

    #[test]
    fn subscriber_rejection_does_not_rollback_records_or_checkpoints() {
        let login = fixtures::sample_login_record();
        let config = fixtures::sample_config_write_record();
        let flusher = OrderedFlusher::default();
        let (mut observer, calls) = probe(vec![
            login.action.clone(),
            AuditAction::Checkpoint,
            config.action.clone(),
            AuditAction::Checkpoint,
        ]);
        observer.accepted = false;
        observer.writes = Some(Arc::clone(&flusher.writes));
        let mut r = Ring::new(flusher, TestSigner, 1);
        r.set_subscriber(Box::new(observer));
        r.append(login).unwrap();
        r.append(config).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 4);
        assert_eq!(r.record_count(), 4);
        assert_eq!(r.flusher().inner.written_lines().len(), 4);
        assert_eq!(r.chain_head(), r.latest().unwrap().hash);
        for record in r.snapshot() {
            if record.action == AuditAction::Checkpoint {
                assert_eq!(record.signature, vec![0xa5; 8]);
            }
        }
    }

    #[test]
    fn rejected_local_write_never_notifies_subscriber() {
        let record = fixtures::sample_login_record();
        let (observer, calls) = probe(vec![record.action.clone()]);
        let mut r = Ring::in_memory();
        r.set_subscriber(Box::new(observer));
        r.flusher().set_next_error(FlusherError::Io("disk full"));
        assert_eq!(
            r.append(record.clone()),
            Err(RingError::Flush(FlusherError::Io("disk full")))
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(r.chain_head(), EMPTY_CHAIN_HEAD);
        assert_eq!(r.record_count(), 0);
        r.append(record).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let before = r.chain_head();
        let mut over_budget = fixtures::sample_config_write_record();
        over_budget.who = "x".repeat(AUDIT_RING_RECORD_BUDGET_BYTES);
        assert_eq!(r.append(over_budget), Err(RingError::OverBudget));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(r.chain_head(), before);
    }

    #[test]
    fn failed_checkpoint_notifies_only_the_already_committed_record() {
        let login = fixtures::sample_login_record();
        let config = fixtures::sample_config_write_record();
        let flusher = OrderedFlusher {
            fail_at: Some(2),
            ..OrderedFlusher::default()
        };
        let (mut observer, calls) = probe(vec![
            login.action.clone(),
            config.action.clone(),
            AuditAction::Checkpoint,
        ]);
        observer.writes = Some(Arc::clone(&flusher.writes));
        let mut r = Ring::new(flusher, TestSigner, 1);
        r.set_subscriber(Box::new(observer));
        assert_eq!(
            r.append(login),
            Err(RingError::Flush(FlusherError::Io("injected write failure")))
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(r.record_count(), 1);
        assert_eq!(r.chain_head(), r.latest().unwrap().hash);
        r.flusher_mut().fail_at = None;
        r.append(config).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert_eq!(r.record_count(), 3);
    }

    #[test]
    fn subscribers_can_be_replaced_and_removed_without_replaying_history() {
        let login = fixtures::sample_login_record();
        let (first, first_calls) = probe(vec![login.action.clone()]);
        let mut r = Ring::in_memory();
        assert!(r.set_subscriber(Box::new(first)).is_none());
        r.append(login.clone()).unwrap();
        let (mut second, second_calls) = probe(vec![login.action.clone()]);
        second.previous_hash = r.chain_head();
        assert!(r.set_subscriber(Box::new(second)).is_some());
        assert_eq!(second_calls.load(Ordering::SeqCst), 0);
        r.append(login.clone()).unwrap();
        assert_eq!(first_calls.load(Ordering::SeqCst), 1);
        assert_eq!(second_calls.load(Ordering::SeqCst), 1);
        assert!(r.remove_subscriber().is_some());
        r.append(login).unwrap();
        assert_eq!(first_calls.load(Ordering::SeqCst), 1);
        assert_eq!(second_calls.load(Ordering::SeqCst), 1);
        assert!(r.remove_subscriber().is_none());
        assert_eq!(r.record_count(), 3);
    }

    #[test]
    fn restoration_never_notifies_even_with_subscriber_installed() {
        let mut old = Ring::new(MemoryFlusher::new(), TestSigner, 1);
        old.append(fixtures::sample_login_record()).unwrap();
        assert_eq!(old.record_count(), 2);
        let config = fixtures::sample_config_write_record();
        let (mut observer, calls) = probe(vec![config.action.clone(), AuditAction::Checkpoint]);
        observer.previous_hash = old.chain_head();
        let mut restored = Ring::new(MemoryFlusher::new(), TestSigner, 1);
        restored.set_subscriber(Box::new(observer));
        for record in old.snapshot() {
            restored.restore_record(record.clone()).unwrap();
        }
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(restored.record_count(), old.record_count());
        assert_eq!(restored.chain_head(), old.chain_head());
        assert!(restored.flusher().written_lines().is_empty());
        let mut corrupt = config.clone();
        corrupt.prev_hash = restored.chain_head();
        corrupt.hash = compute_hash(&corrupt);
        corrupt.who.push('x');
        assert_eq!(
            restored.restore_record(corrupt),
            Err(RingError::InvalidHistory)
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        restored.append(config).unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(restored.record_count(), 4);
        assert_eq!(restored.flusher().written_lines().len(), 2);
    }

    #[test]
    fn capacity_and_budget_match_spec() {
        assert_eq!(AUDIT_RING_CAPACITY, 4096);
        assert_eq!(AUDIT_RING_RECORD_BUDGET_BYTES, 4 * 1024);
        assert_eq!(AUDIT_RING_BYTES, 16 * 1024 * 1024);
    }

    #[test]
    fn empty_ring_has_zero_chain_head() {
        let r = Ring::in_memory();
        assert_eq!(r.chain_head(), EMPTY_CHAIN_HEAD);
        assert_eq!(r.record_count(), 0);
        assert!(r.is_empty());
    }

    #[test]
    fn exhausted_ordinal_never_flushes_or_reuses_a_committed_identity() {
        let mut r = Ring::in_memory();
        r.record_count = u64::MAX - 1;
        r.append(fixtures::sample_login_record()).unwrap();
        assert_eq!(r.record_count(), u64::MAX);
        let head = r.chain_head();
        assert_eq!(
            r.append(fixtures::sample_login_record()),
            Err(RingError::CountExhausted)
        );
        assert_eq!(r.chain_head(), head);
        assert_eq!(r.record_count(), u64::MAX);
        assert_eq!(r.flusher().written_lines().len(), 1);
        let mut next = fixtures::sample_login_record();
        next.prev_hash = head;
        next.hash = compute_hash(&next);
        assert_eq!(r.restore_record(next), Err(RingError::CountExhausted));
        assert_eq!(r.chain_head(), head);
    }

    #[test]
    fn append_advances_chain_head() {
        let mut r = Ring::in_memory();
        let h0 = r.chain_head();
        let h1 = r.append(fixtures::sample_login_record()).unwrap();
        assert_ne!(h0, h1);
        assert_eq!(r.chain_head(), h1);
        assert_eq!(r.record_count(), 1);
    }

    #[test]
    fn append_chains_records() {
        let mut r = Ring::in_memory();
        let h1 = r.append(fixtures::sample_login_record()).unwrap();
        let h2 = r.append(fixtures::sample_config_write_record()).unwrap();
        assert_ne!(h1, h2);
        let snap = r.snapshot();
        assert_eq!(snap.len(), 2);
        assert_eq!(snap[0].prev_hash, EMPTY_CHAIN_HEAD);
        assert_eq!(snap[1].prev_hash, h1);
    }

    #[test]
    fn auth_event_immediate_flush() {
        let mut r = Ring::in_memory();
        r.append(fixtures::sample_login_record()).unwrap();
        // After an auth event the ring SHALL NOT be dirty — the
        // record was flushed synchronously.
        assert!(!r.dirty);
        // The flusher saw the JSONL line.
        assert_eq!(r.flusher().written_lines().len(), 1);
        assert_eq!(r.flusher().flush_count(), 1);
    }

    #[test]
    fn non_auth_event_marks_dirty() {
        let mut r = Ring::in_memory();
        r.append(fixtures::sample_config_write_record()).unwrap();
        // Config write does not flush synchronously — dirty until
        // tick().
        assert!(r.dirty);
        r.tick().unwrap();
        assert!(!r.dirty);
        assert!(r.flusher().flush_count() >= 1);
    }

    #[test]
    fn tick_clears_dirty_only_if_set() {
        let mut r = Ring::in_memory();
        r.tick().unwrap();
        assert_eq!(r.flusher().flush_count(), 0);
        r.append(fixtures::sample_config_write_record()).unwrap();
        r.tick().unwrap();
        assert_eq!(r.flusher().flush_count(), 1);
        r.tick().unwrap();
        // Second tick is a no-op.
        assert_eq!(r.flusher().flush_count(), 1);
    }

    #[test]
    fn chain_head_hex_64_chars() {
        let mut r = Ring::in_memory();
        r.append(fixtures::sample_login_record()).unwrap();
        let hex = r.chain_head_hex();
        assert_eq!(hex.len(), 64);
        assert!(hex.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn append_denial_via_helper() {
        let mut r = Ring::in_memory();
        r.append_denial_event(
            1_700_000_000_000_000_000,
            alloc::string::String::from("op:alice@zenoh"),
            AuditSurface::Zenoh,
            "system_power",
        )
        .unwrap();
        let snap = r.snapshot();
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].action, AuditAction::Deny("system_power".into()));
        assert_eq!(snap[0].code, -1);
    }

    #[test]
    fn rate_limit_first_ten_individual() {
        let mut r = Ring::in_memory();
        let user = alloc::string::String::from("op:alice@zenoh");
        for i in 0..10 {
            r.append_denial_event(
                1_000_000_000 + i,
                user.clone(),
                AuditSurface::Zenoh,
                "system_power",
            )
            .unwrap();
        }
        // First 10 individual records were committed.
        assert_eq!(r.record_count(), 10);
        for rec in r.snapshot() {
            assert!(matches!(rec.action, AuditAction::Deny(_)));
        }
    }

    #[test]
    fn rate_limit_excess_swallowed_then_burst_emitted() {
        let mut r = Ring::in_memory();
        let user = alloc::string::String::from("op:alice@zenoh");
        // 200 denials in <1 s — first 10 individual, remaining 190
        // swallowed until the rate-limit window expires; the next
        // denial outside the window flushes a burst record with
        // count = 190.
        for i in 0..200 {
            r.append_denial_event(
                1_000_000_000 + i,
                user.clone(),
                AuditSurface::Zenoh,
                "system_power",
            )
            .unwrap();
        }
        assert_eq!(r.record_count(), 10, "10 individual + 190 swallowed");
        // Trigger one more denial *after* the 1s window — the
        // limiter SHALL flush a `DENY_BURST { count: 190 }` then
        // record the new denial individually.
        let after_window = 1_000_000_000 + 1_500_000_000;
        r.append_denial_event(
            after_window,
            user.clone(),
            AuditSurface::Zenoh,
            "system_power",
        )
        .unwrap();
        // 10 individual + 1 burst + 1 new individual = 12.
        assert_eq!(r.record_count(), 12);
        let snap = r.snapshot();
        // Find the burst record.
        let burst = snap
            .iter()
            .find(|r| matches!(r.action, AuditAction::DenyBurst { .. }))
            .expect("burst record present");
        match &burst.action {
            AuditAction::DenyBurst { count } => assert_eq!(*count, 190),
            _ => unreachable!(),
        }
    }

    #[test]
    fn ring_truncates_when_capacity_hit() {
        // Simulate a ring with capacity = 4 (smaller version of the
        // 4096-slot real one) by directly manipulating; we use the
        // real capacity but assert we can still append more than
        // capacity and that the in-memory mirror tracks only the
        // most-recent capacity worth.
        let mut r = Ring::in_memory();
        let cap = AUDIT_RING_CAPACITY;
        // 4097 records — exceeds capacity by one.
        for i in 0..(cap + 1) {
            let mut rec = fixtures::sample_login_record();
            rec.ts_ns = 1_000_000_000 + i as u64;
            r.append(rec).unwrap();
        }
        assert_eq!(r.record_count(), (cap + 1) as u64);
        assert_eq!(r.snapshot().len(), cap);
    }

    #[test]
    fn over_budget_record_rejected() {
        let mut r = Ring::in_memory();
        let mut rec = fixtures::sample_login_record();
        // Build a `who` field large enough that the JSONL line
        // exceeds 4 KiB.
        rec.who = alloc::string::String::from_utf8(vec![b'a'; 8 * 1024]).unwrap();
        let err = r.append(rec).unwrap_err();
        assert_eq!(err, RingError::OverBudget);
    }

    use alloc::vec;

    #[test]
    fn chain_head_changes_after_each_commit() {
        let mut r = Ring::in_memory();
        let mut prev = r.chain_head();
        for i in 0..5 {
            let mut rec = fixtures::sample_login_record();
            rec.ts_ns = 1_000_000_000 + i;
            let head = r.append(rec).unwrap();
            assert_ne!(prev, head);
            prev = head;
        }
        assert_eq!(r.record_count(), 5);
    }

    #[test]
    fn config_write_capture_round_trip() {
        let mut r = Ring::in_memory();
        let rec = fixtures::sample_config_write_record();
        let before = rec.before.clone();
        let after = rec.after.clone();
        r.append(rec).unwrap();
        let snap = r.snapshot();
        assert_eq!(snap[0].before, before);
        assert_eq!(snap[0].after, after);
    }

    #[test]
    fn dropping_dirty_does_not_panic() {
        // Dropping a dirty ring SHALL NOT panic; the on-disk JSONL is
        // the source of truth, so losing in-memory dirty state is
        // benign as long as no panic propagates.
        let mut r = Ring::in_memory();
        r.append(fixtures::sample_config_write_record()).unwrap();
        assert!(r.dirty);
        drop(r);
    }

    #[test]
    fn auth_event_record_persists_on_flusher_immediately() {
        let mut r = Ring::in_memory();
        let rec = fixtures::sample_login_record();
        r.append(rec).unwrap();
        let lines = r.flusher().written_lines();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("\"action\":\"auth_login\""));
    }

    #[test]
    fn checkpoint_interval_zero_disables() {
        let mut r = Ring::in_memory();
        r.set_checkpoint_interval(0);
        for i in 0..32 {
            let mut rec = fixtures::sample_login_record();
            rec.ts_ns = 1_000 + i as u64;
            r.append(rec).unwrap();
        }
        for snap in r.snapshot() {
            assert!(!matches!(snap.action, AuditAction::Checkpoint));
        }
    }

    #[test]
    fn json_before_after_null_for_login() {
        let mut r = Ring::in_memory();
        r.append(fixtures::sample_login_record()).unwrap();
        let snap = r.snapshot();
        assert_eq!(snap[0].before, JsonValue::Null);
        assert_eq!(snap[0].after, JsonValue::Null);
    }

    #[test]
    fn resumed_ring_continues_the_chain_and_the_count() {
        let mut first = Ring::in_memory();
        for _ in 0..3 {
            first
                .append(fixtures::sample_config_write_record())
                .unwrap();
        }
        let (head, count) = (first.chain_head(), first.record_count());
        let next = {
            first.append(fixtures::sample_login_record()).unwrap();
            first.latest().unwrap().clone()
        };

        let mut resumed = Ring::in_memory();
        resumed.resume_from(head, count).unwrap();
        resumed.restore_record(next.clone()).unwrap();
        assert_eq!(resumed.record_count(), 4);
        assert_eq!(resumed.chain_head(), first.chain_head());
        assert_eq!(resumed.len(), 1);

        // A record that does not follow the seeded head is refused.
        let mut wrong = Ring::in_memory();
        wrong.resume_from([7; 32], count).unwrap();
        assert_eq!(wrong.restore_record(next), Err(RingError::InvalidHistory));
    }

    #[test]
    fn resuming_needs_an_empty_ring_and_a_chain_that_has_begun() {
        let mut used = Ring::in_memory();
        used.append(fixtures::sample_login_record()).unwrap();
        assert_eq!(used.resume_from([1; 32], 5), Err(RingError::InvalidHistory));
        for (head, count) in [([1; 32], 0), (EMPTY_CHAIN_HEAD, 5)] {
            assert_eq!(
                Ring::in_memory().resume_from(head, count),
                Err(RingError::InvalidHistory)
            );
        }
    }
}
