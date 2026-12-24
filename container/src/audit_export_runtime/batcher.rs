// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Worker-side scheduling over the SPSC reservoir, without a second queue.

use super::envelope;
use smallaios_audit_export::handoff::{
    BatchBudget, BatchTicket, Receiver, Record, SnapshotError, MAX_PAYLOAD_BYTES,
};
use smallaios_audit_export::immudb::MAX_TX_ENTRIES_PER_REQUEST;
use smallaios_audit_export::pipeline::{HaltReason, PipelineConfig, SelfAudit, SendOutcome};

const SNAPSHOT_ATTEMPTS: usize = 3;

/// Whether a copied prefix could have been cut by the wire budget: one more
/// record of the largest admissible size would no longer fit.
fn budget_exhausted(records: &[Record]) -> bool {
    let charged = records.iter().fold(0usize, |total, record| {
        total.saturating_add(record.payload.len() + envelope::RECORD_WIRE_OVERHEAD)
    });
    charged.saturating_add(MAX_PAYLOAD_BYTES + envelope::RECORD_WIRE_OVERHEAD)
        > envelope::RECORD_WIRE_BUDGET
}

#[derive(Debug)]
pub(super) enum Action {
    Idle,
    Dispatch(Vec<Record>),
    Halted(HaltReason),
}

pub(super) struct Batcher {
    receiver: Receiver,
    config: PipelineConfig,
    ticket: Option<BatchTicket>,
    /// Start of the running batch interval: the previous dispatch, or before
    /// the first one, the arrival of the first pending record. Never derived
    /// from the oldest resident record, which eviction keeps replacing.
    interval_start_ms: Option<u64>,
    /// When the outstanding batch was dispatched.
    dispatched_ms: u64,
    last_tx_id: u64,
    halt: Option<HaltReason>,
    backoff_ms: u64,
    next_attempt_ms: u64,
    seen_dropped: u64,
    pending_dropped: u64,
    last_overflow_ms: Option<u64>,
}

impl Batcher {
    pub(super) fn new(receiver: Receiver, config: PipelineConfig, last_tx_id: u64) -> Self {
        Self {
            receiver,
            config,
            ticket: None,
            interval_start_ms: None,
            dispatched_ms: 0,
            last_tx_id,
            halt: None,
            backoff_ms: 0,
            next_attempt_ms: 0,
            seen_dropped: 0,
            pending_dropped: 0,
            last_overflow_ms: None,
        }
    }

    /// Update scheduling without replacing the resident queue or its tickets.
    pub(super) fn initialize_anchor(&mut self, tx_id: u64) -> Result<(), &'static str> {
        if self.last_tx_id != 0 || self.ticket.is_some() || self.halt.is_some() {
            return Err("batcher anchor already active");
        }
        self.last_tx_id = tx_id;
        Ok(())
    }

    /// An explicit authenticated session reload may clear a remote halt.
    /// Caller must first check the replacement writer's complete saved anchor
    /// and authenticated freshness floor against the outgoing writer.
    pub(super) fn resume_after_reload(&mut self) -> Result<(), &'static str> {
        if self.ticket.is_some() {
            return Err("cannot reload with an outstanding batch");
        }
        self.halt = None;
        self.backoff_ms = 0;
        self.next_attempt_ms = 0;
        Ok(())
    }

    /// Update scheduling without replacing the resident queue or its tickets.
    /// Capacity changes require an explicit lifecycle transition, not a hidden
    /// second queue or silent discard of the existing pending records.
    /// A previously scheduled retry keeps its deadline; the new backoff
    /// policy applies to subsequent failures. Batch size/interval apply on
    /// the next poll, without disturbing a currently issued RPC.
    pub(super) fn reconfigure(&mut self, config: PipelineConfig) -> Result<(), &'static str> {
        if config.buffer_bytes != self.config.buffer_bytes {
            return Err("buffer capacity change requires exporter lifecycle transition");
        }
        if config.batch_size == 0
            || config.batch_size > 10_000
            || config.batch_interval_ms == 0
            || config.backoff_initial_ms == 0
            || config.backoff_cap_ms < config.backoff_initial_ms
        {
            return Err("invalid batch scheduling policy");
        }
        self.config = config;
        Ok(())
    }

    pub(super) fn poll(&mut self, now_ms: u64) -> Result<Action, SnapshotError> {
        if let Some(reason) = &self.halt {
            return Ok(Action::Halted(reason.clone()));
        }
        if self.ticket.is_some() || now_ms < self.next_attempt_ms {
            return Ok(Action::Idle);
        }
        let info = match self.receiver.pending_info(SNAPSHOT_ATTEMPTS) {
            Err(SnapshotError::Busy) => return Ok(Action::Idle),
            other => other?,
        };
        let wire_charge = envelope::pending_wire_charge(&info).ok_or(SnapshotError::Corrupt)?;
        // One request is one immudb transaction, which by default holds at
        // most 1,024 entries (D23 addendum). batch_size may be up to 10,000,
        // so the count that cuts a batch is the smaller of the two: a full
        // capped batch dispatches without waiting for batch_size or the timer.
        let limit = (self.config.batch_size as usize).min(MAX_TX_ENTRIES_PER_REQUEST);
        if self.interval_start_ms.is_none() {
            self.interval_start_ms = info.oldest_enqueued_ms;
        }
        let timer_due = self
            .interval_start_ms
            .is_some_and(|start| now_ms.saturating_sub(start) >= self.config.batch_interval_ms);
        if info.records == 0
            || (info.records < limit as u64
                && wire_charge < envelope::RECORD_WIRE_BUDGET
                && !timer_due)
        {
            return Ok(Action::Idle);
        }
        match self.receiver.begin_batch_bounded(
            limit,
            SNAPSHOT_ATTEMPTS,
            BatchBudget {
                max_bytes: envelope::RECORD_WIRE_BUDGET,
                per_record_overhead: envelope::RECORD_WIRE_OVERHEAD,
            },
        ) {
            Ok(Some(batch)) => {
                // The reservoir is non-blocking: a copy that races a producer
                // append or an eviction returns the prefix it already has,
                // which can be far shorter than the records that made this
                // batch due. Dispatching it would split one due batch into
                // extra short transactions, so release it and copy again on
                // the next poll. Once the timer is due a short batch is
                // accepted, so a sustained producer delays a batch by at most
                // `batch_interval_ms`.
                let due = (limit as u64).min(info.records);
                if !timer_due
                    && (batch.records.len() as u64) < due
                    && !budget_exhausted(&batch.records)
                {
                    self.receiver
                        .release(batch.ticket)
                        .map_err(|_| SnapshotError::Corrupt)?;
                    return Ok(Action::Idle);
                }
                self.ticket = Some(batch.ticket);
                self.dispatched_ms = now_ms;
                Ok(Action::Dispatch(batch.records))
            }
            Ok(None) | Err(SnapshotError::Busy) => Ok(Action::Idle),
            Err(error) => Err(error),
        }
    }

    /// Resolve the sole outstanding batch. Success may be passed only after
    /// VerifiedWriter returns its authenticated, durably persisted state.
    /// Retry/halt release the copy's ticket without reinsertion or acknowledgement.
    pub(super) fn resolve(
        &mut self,
        now_ms: u64,
        outcome: SendOutcome,
    ) -> Result<SelfAudit, &'static str> {
        let ticket = self.ticket.take().ok_or("no outstanding batch")?;
        match outcome {
            SendOutcome::Success { new_tx_id } if new_tx_id > self.last_tx_id => {
                self.receiver
                    .acknowledge(ticket)
                    .map_err(|_| "invalid batch acknowledgement")?;
                self.last_tx_id = new_tx_id;
                // Only now does the interval restart. A failed batch stays due,
                // so its retry waits for the backoff and not another interval.
                self.interval_start_ms = Some(self.dispatched_ms);
                self.backoff_ms = 0;
                self.next_attempt_ms = 0;
                Ok(SelfAudit::AttemptOk)
            }
            SendOutcome::Retry { code } => {
                self.receiver
                    .release(ticket)
                    .map_err(|_| "invalid retry ticket")?;
                self.backoff_ms = if self.backoff_ms == 0 {
                    self.config.backoff_initial_ms
                } else {
                    self.backoff_ms
                        .saturating_mul(2)
                        .min(self.config.backoff_cap_ms)
                };
                self.next_attempt_ms = now_ms.saturating_add(self.backoff_ms);
                Ok(SelfAudit::AttemptRetry { code })
            }
            other => {
                self.receiver
                    .release(ticket)
                    .map_err(|_| "invalid halt ticket")?;
                let reason = match other {
                    SendOutcome::Halt(reason) => reason,
                    _ => HaltReason::ProofFailure,
                };
                self.halt = Some(reason.clone());
                Ok(SelfAudit::Halted(reason))
            }
        }
    }

    /// Count local reservoir evictions plus rejected new records from the tap.
    /// A dropped original may still have an already-issued RPC copy in flight.
    pub(super) fn overflow(
        &mut self,
        now_ms: u64,
        rejected_total: u64,
    ) -> Result<Option<SelfAudit>, SnapshotError> {
        let info = match self.receiver.pending_info(SNAPSHOT_ATTEMPTS) {
            Err(SnapshotError::Busy) => return Ok(None),
            other => other?,
        };
        let total = info.dropped_total.saturating_add(rejected_total);
        self.pending_dropped = self
            .pending_dropped
            .saturating_add(total.saturating_sub(self.seen_dropped));
        self.seen_dropped = total;
        if self.pending_dropped == 0
            || self.last_overflow_ms.is_some_and(|last| {
                now_ms.saturating_sub(last) < self.config.overflow_log_interval_ms
            })
        {
            return Ok(None);
        }
        // SelfAudit's wire counter is u32. Preserve any excess for later
        // throttled summaries instead of silently truncating a u64 count.
        let reported = self.pending_dropped.min(u64::from(u32::MAX)) as u32;
        self.pending_dropped -= u64::from(reported);
        self.last_overflow_ms = Some(now_ms);
        Ok(Some(SelfAudit::Overflow { dropped: reported }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smallaios_audit_export::handoff::{self, Producer};

    fn setup(capacity: usize) -> (Producer, Batcher) {
        let (producer, receiver) = handoff::channel(capacity).unwrap();
        let config = PipelineConfig {
            batch_size: 2,
            batch_interval_ms: 100,
            buffer_bytes: capacity,
            backoff_initial_ms: 10,
            backoff_cap_ms: 40,
            ..PipelineConfig::default()
        };
        (producer, Batcher::new(receiver, config, 0))
    }

    fn dispatch(b: &mut Batcher, at: u64) -> Vec<Record> {
        match b.poll(at).unwrap() {
            Action::Dispatch(records) => records,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn size_time_empty_and_inflight_dispatch_gates() {
        let (mut p, mut b) = setup(100);
        assert!(matches!(b.poll(1000).unwrap(), Action::Idle));
        p.try_append(10, b"a");
        assert!(matches!(b.poll(109).unwrap(), Action::Idle));
        assert_eq!(dispatch(&mut b, 110).len(), 1);
        assert!(matches!(b.poll(1000).unwrap(), Action::Idle));
        b.resolve(111, SendOutcome::Success { new_tx_id: 1 })
            .unwrap();
        p.try_append(120, b"b");
        p.try_append(120, b"c");
        assert_eq!(dispatch(&mut b, 120).len(), 2);
    }

    /// Regression: with the reservoir evicting its oldest record on every
    /// append, no resident record ever reaches the interval's age.
    #[test]
    fn sustained_eviction_cannot_postpone_the_interval() {
        let (mut producer, mut batcher) = setup(40); // exactly two 17-byte records
        let mut cfg = batcher.config.clone();
        cfg.batch_size = 100;
        batcher.reconfigure(cfg).unwrap();
        let mut sent = Vec::new();
        for now in 0..=350u64 {
            producer.try_append(now, &[now as u8]);
            if let Action::Dispatch(records) = batcher.poll(now).unwrap() {
                assert_eq!(records.last().unwrap().enqueued_ms, now);
                sent.push(now);
                let new_tx_id = sent.len() as u64;
                batcher
                    .resolve(now, SendOutcome::Success { new_tx_id })
                    .unwrap();
            }
        }
        assert_eq!(sent, [100, 200, 300]);
    }

    #[test]
    fn interval_runs_from_the_previous_dispatch_and_restarts_only_on_success() {
        let (mut p, mut b) = setup(100);
        p.try_append(50, b"a");
        assert!(matches!(b.poll(149).unwrap(), Action::Idle));
        let first = dispatch(&mut b, 150);
        // The interval has elapsed for this batch, so only backoff delays it.
        b.resolve(155, SendOutcome::Retry { code: 14 }).unwrap();
        assert!(matches!(b.poll(164).unwrap(), Action::Idle));
        assert_eq!(dispatch(&mut b, 165), first);
        b.resolve(170, SendOutcome::Success { new_tx_id: 1 })
            .unwrap();
        // Counted from the dispatch at 165, not from this record or the reply.
        p.try_append(200, b"b");
        assert!(matches!(b.poll(264).unwrap(), Action::Idle));
        assert_eq!(dispatch(&mut b, 265).len(), 1);
        b.resolve(265, SendOutcome::Success { new_tx_id: 2 })
            .unwrap();
        // Idle intervals send nothing; a live interval change applies at once.
        assert!(matches!(b.poll(10_000).unwrap(), Action::Idle));
        p.try_append(10_000, b"c");
        let mut cfg = b.config.clone();
        cfg.batch_interval_ms = 20_000;
        b.reconfigure(cfg.clone()).unwrap();
        assert!(matches!(b.poll(10_001).unwrap(), Action::Idle));
        cfg.batch_interval_ms = 100;
        b.reconfigure(cfg).unwrap();
        assert_eq!(dispatch(&mut b, 10_002).len(), 1);
    }

    #[test]
    fn wire_budget_dispatches_before_count_or_timer_and_ack_covers_only_that_prefix() {
        use smallaios_audit_export::handoff::{FRAME_BYTES, MAX_PAYLOAD_BYTES};
        let total = 1000;
        let (mut producer, mut batcher) = setup(total * (FRAME_BYTES + MAX_PAYLOAD_BYTES));
        let mut cfg = batcher.config.clone();
        cfg.batch_size = 10_000;
        batcher.reconfigure(cfg).unwrap();
        for ordinal in 0..total {
            let mut payload = [0; MAX_PAYLOAD_BYTES];
            payload[..8].copy_from_slice(&(ordinal as u64).to_le_bytes());
            producer.try_append(0, &payload);
        }
        let first = dispatch(&mut batcher, 0);
        let fitting =
            envelope::RECORD_WIRE_BUDGET / (MAX_PAYLOAD_BYTES + envelope::RECORD_WIRE_OVERHEAD);
        assert_eq!(first.len(), fitting);
        assert!(fitting < total && total < 10_000);
        assert_eq!(
            batcher.receiver.pending_info(1).unwrap().records,
            total as u64
        );
        batcher.resolve(0, SendOutcome::Retry { code: -5 }).unwrap();
        assert!(matches!(batcher.poll(9).unwrap(), Action::Idle));
        let retry = dispatch(&mut batcher, 10);
        assert_eq!(retry, first);
        batcher
            .resolve(10, SendOutcome::Success { new_tx_id: 1 })
            .unwrap();
        assert_eq!(
            batcher.receiver.pending_info(1).unwrap().records,
            (total - fitting) as u64
        );
        assert!(matches!(batcher.poll(109).unwrap(), Action::Idle));
        let rest = dispatch(&mut batcher, 110);
        assert_eq!(rest.len(), total - fitting);
        assert_eq!(
            u64::from_le_bytes(rest[0].payload[..8].try_into().unwrap()),
            fitting as u64
        );
        batcher
            .resolve(110, SendOutcome::Success { new_tx_id: 2 })
            .unwrap();
        assert_eq!(batcher.receiver.pending_info(1).unwrap().records, 0);
    }

    /// Append one eight-byte record per ordinal; the payload is the ordinal.
    fn append_ordinals(producer: &mut Producer, ordinals: std::ops::Range<u64>) {
        for ordinal in ordinals {
            producer.try_append(0, &ordinal.to_le_bytes());
        }
    }

    fn ordinals(records: &[Record]) -> Vec<u64> {
        records
            .iter()
            .map(|record| u64::from_le_bytes(record.payload[..8].try_into().unwrap()))
            .collect()
    }

    fn pending(batcher: &Batcher) -> u64 {
        batcher.receiver.pending_info(1).unwrap().records
    }

    #[test]
    fn entry_cap_cuts_before_batch_size_and_acknowledges_only_the_capped_prefix() {
        use smallaios_audit_export::handoff::FRAME_BYTES;
        let total = 2_500u64;
        let (mut producer, mut batcher) = setup(total as usize * (FRAME_BYTES + 8));
        let mut cfg = batcher.config.clone();
        cfg.batch_size = 10_000;
        batcher.reconfigure(cfg).unwrap();
        append_ordinals(&mut producer, 0..total);
        assert_eq!(pending(&batcher), total);

        // 2,500 pending is below batch_size, the timer has not fired and the
        // wire charge is tiny, yet a full 1,024-record batch is due at once.
        let first = dispatch(&mut batcher, 0);
        assert_eq!(first.len(), MAX_TX_ENTRIES_PER_REQUEST);
        assert_eq!(ordinals(&first), (0..1024).collect::<Vec<_>>());
        assert_eq!(pending(&batcher), total);

        // A retry resends the identical prefix, not a larger one.
        batcher.resolve(0, SendOutcome::Retry { code: 14 }).unwrap();
        assert!(matches!(batcher.poll(9).unwrap(), Action::Idle));
        assert_eq!(dispatch(&mut batcher, 10), first);
        batcher
            .resolve(10, SendOutcome::Success { new_tx_id: 1 })
            .unwrap();
        assert_eq!(pending(&batcher), total - 1024);

        let second = dispatch(&mut batcher, 10);
        assert_eq!(ordinals(&second), (1024..2048).collect::<Vec<_>>());
        batcher
            .resolve(10, SendOutcome::Success { new_tx_id: 2 })
            .unwrap();
        assert_eq!(pending(&batcher), 452);

        // The 452-record tail is below the cap, so only the timer sends it,
        // one interval after the previous dispatch at 10.
        assert!(matches!(batcher.poll(109).unwrap(), Action::Idle));
        let tail = dispatch(&mut batcher, 110);
        assert_eq!(ordinals(&tail), (2048..total).collect::<Vec<_>>());
        batcher
            .resolve(110, SendOutcome::Success { new_tx_id: 3 })
            .unwrap();
        assert_eq!(pending(&batcher), 0);
    }

    /// Regression for the live 2,048-record split, whose first transaction
    /// held 36 entries: a copy racing producer appends used to dispatch
    /// whatever prefix it had. While the timer is not due, every dispatched
    /// batch must be a full capped, contiguous FIFO prefix.
    #[test]
    fn concurrent_appends_never_dispatch_a_short_capped_batch() {
        use smallaios_audit_export::handoff::{AppendOutcome, FRAME_BYTES};
        const TOTAL: u64 = 6 * MAX_TX_ENTRIES_PER_REQUEST as u64 + 300;
        let (mut producer, mut batcher) = setup(TOTAL as usize * (FRAME_BYTES + 8));
        let mut cfg = batcher.config.clone();
        cfg.batch_size = 10_000;
        cfg.batch_interval_ms = 60_000;
        batcher.reconfigure(cfg).unwrap();
        let appender = std::thread::spawn(move || {
            for ordinal in 0..TOTAL {
                assert!(matches!(
                    producer.try_append(0, &ordinal.to_le_bytes()),
                    AppendOutcome::Accepted { evicted: 0, .. }
                ));
            }
        });
        let mut next = 0u64;
        let mut tx_id = 0;
        let mut polls = 0u64;
        while next + (MAX_TX_ENTRIES_PER_REQUEST as u64) <= TOTAL {
            polls += 1;
            assert!(polls < 50_000_000, "capped batches never became due");
            match batcher.poll(0).unwrap() {
                Action::Idle => std::hint::spin_loop(),
                Action::Dispatch(records) => {
                    assert_eq!(records.len(), MAX_TX_ENTRIES_PER_REQUEST, "short batch");
                    let want: Vec<u64> = (next..next + records.len() as u64).collect();
                    assert_eq!(ordinals(&records), want);
                    next += records.len() as u64;
                    tx_id += 1;
                    batcher
                        .resolve(0, SendOutcome::Success { new_tx_id: tx_id })
                        .unwrap();
                }
                Action::Halted(reason) => panic!("{reason:?}"),
            }
        }
        appender.join().unwrap();
        // The sub-cap tail goes only when the timer is due.
        assert!(matches!(batcher.poll(59_999).unwrap(), Action::Idle));
        let tail = dispatch(&mut batcher, 60_000);
        assert_eq!(ordinals(&tail), (next..TOTAL).collect::<Vec<_>>());
    }

    #[test]
    fn live_batch_size_change_across_the_entry_cap_keeps_queue_and_ticket() {
        use smallaios_audit_export::handoff::FRAME_BYTES;
        let total = 2_100u64;
        let (mut producer, mut batcher) = setup(total as usize * (FRAME_BYTES + 8));
        append_ordinals(&mut producer, 0..total);
        let mut cfg = batcher.config.clone();
        cfg.batch_size = 1_500;
        batcher.reconfigure(cfg.clone()).unwrap();
        let first = dispatch(&mut batcher, 0);
        assert_eq!(first.len(), MAX_TX_ENTRIES_PER_REQUEST);

        // Lowering batch_size below the cap while a batch is in flight
        // neither replaces the queue nor drops the outstanding ticket.
        cfg.batch_size = 1_000;
        batcher.reconfigure(cfg.clone()).unwrap();
        assert!(matches!(batcher.poll(0).unwrap(), Action::Idle));
        assert_eq!(pending(&batcher), total);
        batcher
            .resolve(0, SendOutcome::Success { new_tx_id: 1 })
            .unwrap();
        let second = dispatch(&mut batcher, 0);
        assert_eq!(ordinals(&second), (1024..2024).collect::<Vec<_>>());

        // Raising it above the cap again keeps the cap as the limit.
        cfg.batch_size = 10_000;
        batcher.reconfigure(cfg).unwrap();
        batcher
            .resolve(0, SendOutcome::Success { new_tx_id: 2 })
            .unwrap();
        assert_eq!(pending(&batcher), 76);
        assert!(matches!(batcher.poll(0).unwrap(), Action::Idle));
        assert_eq!(
            ordinals(&dispatch(&mut batcher, 100)),
            (2024..total).collect::<Vec<_>>()
        );
    }

    #[test]
    fn retry_overflow_uses_one_budget_without_resurrecting_old_copy() {
        let (mut p, mut b) = setup(40); // exactly two 17-byte records
        p.try_append(0, b"a");
        p.try_append(0, b"b");
        let first = dispatch(&mut b, 0);
        p.try_append(1, b"c");
        p.try_append(1, b"d");
        b.resolve(2, SendOutcome::Retry { code: 14 }).unwrap();
        assert!(matches!(b.poll(11).unwrap(), Action::Idle));
        let retry = dispatch(&mut b, 12);
        assert_eq!(
            retry
                .iter()
                .map(|r| r.payload.as_slice())
                .collect::<Vec<_>>(),
            [b"c", b"d"]
        );
        assert!(retry[0].offset > first[1].offset);
        let info = b.receiver.pending_info(3).unwrap();
        assert_eq!(info.bytes, 34);
        assert_eq!(info.records, 2);
        assert_eq!(
            b.overflow(12, 0).unwrap(),
            Some(SelfAudit::Overflow { dropped: 2 })
        );
    }

    #[test]
    fn success_after_oldest_eviction_never_acknowledges_newer_records() {
        let (mut p, mut b) = setup(40);
        p.try_append(0, b"a");
        p.try_append(0, b"b");
        dispatch(&mut b, 0);
        p.try_append(1, b"c");
        p.try_append(1, b"d");
        b.resolve(2, SendOutcome::Success { new_tx_id: 1 }).unwrap();
        let next = dispatch(&mut b, 2);
        assert_eq!(next[0].payload, b"c");
        assert_eq!(next[1].payload, b"d");
    }

    #[test]
    fn retry_keeps_stable_record_identity_and_backoff_caps_then_resets() {
        let (mut p, mut b) = setup(100);
        p.try_append(0, b"a");
        p.try_append(0, b"b");
        let expected = dispatch(&mut b, 0);
        for (now, delay) in [(0, 10), (10, 20), (30, 40), (70, 40)] {
            if now > 0 {
                assert_eq!(dispatch(&mut b, now), expected);
            }
            b.resolve(now, SendOutcome::Retry { code: 14 }).unwrap();
            assert_eq!(b.backoff_ms, delay);
            assert!(matches!(b.poll(now + delay - 1).unwrap(), Action::Idle));
        }
        assert_eq!(dispatch(&mut b, 110), expected);
        b.resolve(111, SendOutcome::Success { new_tx_id: 7 })
            .unwrap();
        assert_eq!(b.backoff_ms, 0);
        assert_eq!(b.last_tx_id, 7);
        assert!(matches!(b.poll(1000).unwrap(), Action::Idle));
    }

    #[test]
    fn halt_and_spurious_success_cannot_acknowledge_resident_records() {
        let (mut p, mut b) = setup(100);
        assert!(b.resolve(0, SendOutcome::Success { new_tx_id: 1 }).is_err());
        p.try_append(0, b"a");
        p.try_append(0, b"b");
        dispatch(&mut b, 0);
        assert_eq!(
            b.resolve(0, SendOutcome::Success { new_tx_id: 0 }).unwrap(),
            SelfAudit::Halted(HaltReason::ProofFailure)
        );
        assert_eq!(b.receiver.pending_info(3).unwrap().records, 2);
        assert!(matches!(
            b.poll(u64::MAX).unwrap(),
            Action::Halted(HaltReason::ProofFailure)
        ));
    }

    #[test]
    fn live_batch_size_change_preserves_the_queue_and_inflight_ticket() {
        let (mut p, mut b) = setup(100);
        p.try_append(0, b"a");
        p.try_append(0, b"b");
        p.try_append(0, b"c");
        let mut cfg = b.config.clone();
        cfg.batch_size = 1;
        b.reconfigure(cfg.clone()).unwrap();
        assert_eq!(dispatch(&mut b, 0)[0].payload, b"a");
        cfg.batch_size = 2;
        b.reconfigure(cfg.clone()).unwrap();
        b.resolve(1, SendOutcome::Success { new_tx_id: 1 }).unwrap();
        assert_eq!(dispatch(&mut b, 1).len(), 2);
        cfg.buffer_bytes *= 2;
        assert!(b.reconfigure(cfg).is_err());
        assert_eq!(b.receiver.pending_info(3).unwrap().bytes, 34);
    }

    #[test]
    fn overflow_summary_is_throttled_and_retains_large_counts() {
        let (_, mut b) = setup(100);
        assert_eq!(
            b.overflow(0, u64::from(u32::MAX) + 2).unwrap(),
            Some(SelfAudit::Overflow { dropped: u32::MAX })
        );
        assert_eq!(b.overflow(59_999, u64::from(u32::MAX) + 2).unwrap(), None);
        assert_eq!(
            b.overflow(60_000, u64::from(u32::MAX) + 3).unwrap(),
            Some(SelfAudit::Overflow { dropped: 3 })
        );
        assert_eq!(b.overflow(120_000, u64::from(u32::MAX) + 3).unwrap(), None);
    }

    #[test]
    fn policy_change_keeps_existing_retry_deadline_but_caps_next_delay() {
        let (mut p, mut b) = setup(100);
        p.try_append(0, b"a");
        p.try_append(0, b"b");
        dispatch(&mut b, 0);
        b.resolve(0, SendOutcome::Retry { code: 14 }).unwrap();
        let mut cfg = b.config.clone();
        cfg.backoff_initial_ms = 2;
        cfg.backoff_cap_ms = 4;
        b.reconfigure(cfg).unwrap();
        assert!(matches!(b.poll(9).unwrap(), Action::Idle));
        dispatch(&mut b, 10);
        b.resolve(10, SendOutcome::Retry { code: 14 }).unwrap();
        assert_eq!(b.backoff_ms, 4);
        assert_eq!(b.next_attempt_ms, 14);
    }
}
