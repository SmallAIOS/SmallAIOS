// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Single-producer/single-consumer, overwrite-oldest pending-record reservoir.
//!
//! One allocation of atomic bytes holds all pending records, including originals
//! whose worker copies are in flight. A frame is a little-endian length and
//! enqueue timestamp (eight bytes each), followed by its payload. All 16 header
//! bytes count against the capacity; there is no second ingress/pending queue.
//! Creation allocates; [`Producer::try_append`] neither allocates nor frees,
//! takes no locks, retries no CAS, and never waits for the receiver. Its work is
//! bounded by the payload limit plus the number of resident frames it retires.
//!
//! # Concurrency argument and limits
//!
//! The handles cannot be cloned, and mutation requires `&mut self`. Only the
//! producer writes bytes/publication metadata; only the receiver writes the
//! acknowledgement watermark. Every shared access is sequentially consistent,
//! including **each byte**. The producer brackets changes with odd/even versions.
//! A record copy is accepted only between equal even versions. In the single SC
//! order, no bracketed write can fall between those observations. Versions and
//! absolute cursors never wrap, preventing ABA. There are no concurrent plain
//! loads/stores, unsafe blocks, or read-side guards that could stall the producer.
//! This argument assumes the target implements the Rust atomics contract; these
//! tests are not a machine-level memory-model proof.
//!
//! Each record is validated separately, allowing progress between appends rather
//! than requiring a whole batch-sized quiet interval. A continuously busy writer
//! can starve the receiver: bounded attempts then return [`SnapshotError::Busy`].
//! A paused producer in an odd publication also yields Busy, never a mixed copy.
//! Exhausted counters permanently reject new appends without changing the last
//! stable publication; previously retained records remain drainable.
//!
//! # Retirement is not a claim about the remote server
//!
//! A successful append may evict originals already copied for an RPC. The
//! eviction counter measures **local pending-reservoir retirement**, not proven
//! remote loss: an in-flight network request cannot be retracted. Acknowledge
//! the opaque ticket only after verification and durable state persistence;
//! release it on retry/halt. Release never reinserts data or resurrects evictions.
//! Oversized new records are rejected without evicting retained records; the tap
//! must account for those rejected new records separately from `dropped_total`.

use alloc::{boxed::Box, sync::Arc, vec::Vec};
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering::SeqCst};

pub const FRAME_BYTES: usize = 16;
/// A full 4 KiB audit JSONL record plus its stable u64 ordinal prefix.
pub const MAX_PAYLOAD_BYTES: usize = 4096 + 8;
pub const MAX_CAPACITY_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_BATCH_RECORDS: usize = 10_000;
pub const MAX_SNAPSHOT_ATTEMPTS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreateError {
    InvalidCapacity,
    Allocation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppendOutcome {
    Accepted { offset: u64, evicted: u64 },
    TooLarge,
    Exhausted,
    Corrupt,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotError {
    Busy,
    OutstandingBatch,
    InvalidBatchSize,
    /// The first pending payload plus its caller-supplied charge cannot fit.
    /// No payload is copied, ticket issued or record acknowledged.
    BudgetTooSmall,
    Corrupt,
}

/// Worker-side byte limit, independent of the single resident-ring capacity.
/// Every copied record costs payload.len() + per_record_overhead. This can
/// conservatively bound a later encoding without parsing payloads or creating
/// a second queue. Arithmetic overflow is treated as not fitting the budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatchBudget {
    pub max_bytes: usize,
    pub per_record_overhead: usize,
}

/// Pending originals, excluding acknowledged data even before producer reclaim.
/// Includes in-flight originals that have not been evicted or acknowledged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingInfo {
    pub records: u64,
    pub bytes: usize,
    pub oldest_enqueued_ms: Option<u64>,
    /// Local overflow evictions, including any originals with in-flight copies.
    pub dropped_total: u64,
    pub exhausted: bool,
}

impl PendingInfo {
    /// Saturates at zero if the supplied clock precedes the enqueue timestamp.
    pub fn oldest_age_ms(&self, now_ms: u64) -> Option<u64> {
        self.oldest_enqueued_ms.map(|at| now_ms.saturating_sub(at))
    }
}

/// An owned worker copy. `offset` is a stable identity within this channel's
/// lifetime, including across released/retried batches. It is not a global ID.
#[derive(Debug, PartialEq, Eq)]
pub struct Record {
    pub offset: u64,
    pub enqueued_ms: u64,
    pub payload: Vec<u8>,
}

#[derive(Debug)]
pub struct Batch {
    pub records: Vec<Record>,
    pub ticket: BatchTicket,
}

/// Opaque, non-cloneable authority to retire one captured contiguous prefix.
/// Dropping it without acknowledgement/release leaves the receiver busy.
#[derive(Debug)]
pub struct BatchTicket {
    shared: Arc<Shared>,
    range: TicketRange,
}

/// A foreign/mismatched ticket is returned intact so its owner can release it.
#[derive(Debug)]
pub struct InvalidTicket {
    pub ticket: BatchTicket,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TicketRange {
    start: u64,
    end: u64,
    start_seq: u64,
    end_seq: u64,
}

#[derive(Clone, Copy, Debug, Default)]
struct Bounds {
    head: u64,
    tail: u64,
    head_seq: u64,
    tail_seq: u64,
}

impl Bounds {
    fn valid(self, capacity: u64) -> bool {
        let Some(bytes) = self.tail.checked_sub(self.head) else {
            return false;
        };
        let Some(records) = self.tail_seq.checked_sub(self.head_seq) else {
            return false;
        };
        bytes <= capacity && records <= bytes / FRAME_BYTES as u64 && (bytes == 0) == (records == 0)
    }
}

struct Shared {
    bytes: Box<[AtomicU8]>,
    version: AtomicU64,
    head: AtomicU64,
    tail: AtomicU64,
    head_seq: AtomicU64,
    tail_seq: AtomicU64,
    dropped: AtomicU64,
    exhausted: AtomicBool,
    acknowledged: AtomicU64,
}

impl core::fmt::Debug for Shared {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        // Tickets/errors must not dump up to 64 MiB of audit payload bytes.
        formatter
            .debug_struct("Shared")
            .field("capacity_bytes", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

impl Shared {
    fn bounds(&self) -> Bounds {
        Bounds {
            head: self.head.load(SeqCst),
            tail: self.tail.load(SeqCst),
            head_seq: self.head_seq.load(SeqCst),
            tail_seq: self.tail_seq.load(SeqCst),
        }
    }

    fn read_u64(&self, offset: u64) -> u64 {
        let mut bytes = [0; 8];
        let mut index = (offset % self.bytes.len() as u64) as usize;
        for byte in &mut bytes {
            *byte = self.bytes[index].load(SeqCst);
            index = (index + 1) % self.bytes.len();
        }
        u64::from_le_bytes(bytes)
    }

    /// Callers check the header lies inside a validated candidate byte range.
    /// Even torn lengths are bounded before allocation/index arithmetic.
    fn frame(&self, offset: u64, tail: u64) -> Option<(u64, u64, usize)> {
        let payload_start = offset.checked_add(FRAME_BYTES as u64)?;
        if payload_start > tail {
            return None;
        }
        let length = usize::try_from(self.read_u64(offset)).ok()?;
        if length > MAX_PAYLOAD_BYTES {
            return None;
        }
        let end = payload_start.checked_add(length as u64)?;
        if end > tail || end.checked_sub(offset)? > self.bytes.len() as u64 {
            return None;
        }
        let timestamp = self.read_u64(offset.checked_add(8)?);
        Some((end, timestamp, length))
    }

    fn write_bytes(&self, offset: u64, bytes: &[u8]) {
        let mut index = (offset % self.bytes.len() as u64) as usize;
        for byte in bytes {
            self.bytes[index].store(*byte, SeqCst);
            index = (index + 1) % self.bytes.len();
        }
    }
}

/// Sole byte writer. Move it to the serialized audit-ring owner; do not wrap it
/// in a contended lock and call that a non-blocking multi-producer channel.
#[derive(Debug)]
pub struct Producer {
    shared: Arc<Shared>,
    bounds: Bounds,
    version: u64,
    dropped: u64,
}

/// Sole worker/acknowledgement writer. Only one batch can be outstanding.
#[derive(Debug)]
pub struct Receiver {
    shared: Arc<Shared>,
    acknowledged: u64,
    acknowledged_seq: u64,
    outstanding: Option<TicketRange>,
}

/// Preallocate a channel. Small capacities are useful for tests; configuration
/// validation enforces the operator-facing 1–64 MiB range separately.
pub fn channel(capacity_bytes: usize) -> Result<(Producer, Receiver), CreateError> {
    if !(FRAME_BYTES..=MAX_CAPACITY_BYTES).contains(&capacity_bytes) {
        return Err(CreateError::InvalidCapacity);
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(capacity_bytes)
        .map_err(|_| CreateError::Allocation)?;
    bytes.resize_with(capacity_bytes, || AtomicU8::new(0));
    let shared = Arc::new(Shared {
        bytes: bytes.into_boxed_slice(),
        version: AtomicU64::new(0),
        head: AtomicU64::new(0),
        tail: AtomicU64::new(0),
        head_seq: AtomicU64::new(0),
        tail_seq: AtomicU64::new(0),
        dropped: AtomicU64::new(0),
        exhausted: AtomicBool::new(false),
        acknowledged: AtomicU64::new(0),
    });
    Ok((
        Producer {
            shared: Arc::clone(&shared),
            bounds: Bounds::default(),
            version: 0,
            dropped: 0,
        },
        Receiver {
            shared,
            acknowledged: 0,
            acknowledged_seq: 0,
            outstanding: None,
        },
    ))
}

impl Producer {
    /// Append without waiting, allocating, freeing, or wrapping any counter.
    /// Oversize rejection leaves retained records unchanged (including no ack
    /// reclaim). A later acceptable append can reclaim that acknowledged prefix.
    pub fn try_append(&mut self, enqueued_ms: u64, payload: &[u8]) -> AppendOutcome {
        self.try_append_parts(enqueued_ms, &[], payload)
    }

    /// Copy two borrowed slices as one frame, avoiding a temporary producer
    /// allocation for an identity prefix. Both parts share the same byte cap.
    pub fn try_append_parts(
        &mut self,
        enqueued_ms: u64,
        first: &[u8],
        second: &[u8],
    ) -> AppendOutcome {
        let Some(length) = first.len().checked_add(second.len()) else {
            return AppendOutcome::TooLarge;
        };
        let Some(needed) = length.checked_add(FRAME_BYTES) else {
            return AppendOutcome::TooLarge;
        };
        if length > MAX_PAYLOAD_BYTES || needed > self.shared.bytes.len() {
            return AppendOutcome::TooLarge;
        }
        if self.shared.exhausted.load(SeqCst) {
            return AppendOutcome::Exhausted;
        }
        let Some(version) = self.version.checked_add(2) else {
            return self.exhaust();
        };
        let Some(tail) = self.bounds.tail.checked_add(needed as u64) else {
            return self.exhaust();
        };
        let Some(tail_seq) = self.bounds.tail_seq.checked_add(1) else {
            return self.exhaust();
        };
        let mut bounds = self.bounds;
        let ack = self.shared.acknowledged.load(SeqCst);
        if !bounds.valid(self.shared.bytes.len() as u64) || ack > bounds.tail {
            return AppendOutcome::Corrupt;
        }
        // Compute the entire retirement plan before changing any publication.
        // Acknowledgements are opaque, but still validate frame alignment.
        while bounds.head < ack {
            if !self.advance_head(&mut bounds) || bounds.head > ack {
                return AppendOutcome::Corrupt;
            }
        }
        let acknowledged_head_seq = bounds.head_seq;
        while tail - bounds.head > self.shared.bytes.len() as u64 {
            if !self.advance_head(&mut bounds) {
                return AppendOutcome::Corrupt;
            }
        }
        let evicted = bounds.head_seq - acknowledged_head_seq;
        let Some(dropped) = self.dropped.checked_add(evicted) else {
            return self.exhaust();
        };
        let offset = self.bounds.tail;
        bounds.tail = tail;
        bounds.tail_seq = tail_seq;
        self.shared.version.store(version - 1, SeqCst);
        self.shared
            .write_bytes(offset, &(length as u64).to_le_bytes());
        self.shared
            .write_bytes(offset + 8, &enqueued_ms.to_le_bytes());
        self.shared.write_bytes(offset + FRAME_BYTES as u64, first);
        self.shared
            .write_bytes(offset + FRAME_BYTES as u64 + first.len() as u64, second);
        self.shared.head.store(bounds.head, SeqCst);
        self.shared.tail.store(bounds.tail, SeqCst);
        self.shared.head_seq.store(bounds.head_seq, SeqCst);
        self.shared.tail_seq.store(bounds.tail_seq, SeqCst);
        self.shared.dropped.store(dropped, SeqCst);
        self.bounds = bounds;
        self.dropped = dropped;
        self.version = version;
        self.shared.version.store(version, SeqCst);
        AppendOutcome::Accepted { offset, evicted }
    }

    fn exhaust(&self) -> AppendOutcome {
        // No bracket/data mutation: the previous even publication stays usable.
        self.shared.exhausted.store(true, SeqCst);
        AppendOutcome::Exhausted
    }

    fn advance_head(&self, bounds: &mut Bounds) -> bool {
        if bounds.head_seq >= bounds.tail_seq {
            return false;
        }
        let Some((end, _, _)) = self.shared.frame(bounds.head, bounds.tail) else {
            return false;
        };
        bounds.head = end;
        bounds.head_seq += 1; // Strictly less than the checked tail sequence.
        true
    }
}

struct Copied {
    record: Record,
    sequence: u64,
    end: u64,
    snapshot_tail: u64,
}

enum ReadResult {
    Record(Copied),
    Empty,
    Evicted,
    BudgetExceeded,
}

impl Receiver {
    /// Attempts are clamped to MAX_SNAPSHOT_ATTEMPTS; zero returns Busy.
    pub fn pending_info(&self, attempts: usize) -> Result<PendingInfo, SnapshotError> {
        for _ in 0..attempts.min(MAX_SNAPSHOT_ATTEMPTS) {
            let version = self.shared.version.load(SeqCst);
            if version & 1 != 0 {
                continue;
            }
            let bounds = self.shared.bounds();
            let dropped_total = self.shared.dropped.load(SeqCst);
            let exhausted = self.shared.exhausted.load(SeqCst);
            let info = self.pending_candidate(bounds, dropped_total, exhausted);
            if self.shared.version.load(SeqCst) == version {
                return info;
            }
        }
        Err(SnapshotError::Busy)
    }

    fn pending_candidate(
        &self,
        bounds: Bounds,
        dropped_total: u64,
        exhausted: bool,
    ) -> Result<PendingInfo, SnapshotError> {
        let (head, sequence) = self.pending_start(bounds)?;
        let oldest_enqueued_ms = if head == bounds.tail {
            None
        } else {
            Some(
                self.shared
                    .frame(head, bounds.tail)
                    .ok_or(SnapshotError::Corrupt)?
                    .1,
            )
        };
        Ok(PendingInfo {
            records: bounds.tail_seq - sequence,
            bytes: (bounds.tail - head) as usize,
            oldest_enqueued_ms,
            dropped_total,
            exhausted,
        })
    }

    fn pending_start(&self, bounds: Bounds) -> Result<(u64, u64), SnapshotError> {
        if !bounds.valid(self.shared.bytes.len() as u64)
            || self.acknowledged > bounds.tail
            || self.acknowledged_seq > bounds.tail_seq
        {
            return Err(SnapshotError::Corrupt);
        }
        let position = if self.acknowledged > bounds.head {
            (self.acknowledged, self.acknowledged_seq)
        } else {
            (bounds.head, bounds.head_seq)
        };
        self.validate_position(bounds, position)?;
        Ok(position)
    }

    fn validate_position(
        &self,
        bounds: Bounds,
        (offset, sequence): (u64, u64),
    ) -> Result<(), SnapshotError> {
        let after_head = offset
            .checked_sub(bounds.head)
            .ok_or(SnapshotError::Corrupt)?;
        let before_tail = bounds
            .tail
            .checked_sub(offset)
            .ok_or(SnapshotError::Corrupt)?;
        let preceding = sequence
            .checked_sub(bounds.head_seq)
            .ok_or(SnapshotError::Corrupt)?;
        let following = bounds
            .tail_seq
            .checked_sub(sequence)
            .ok_or(SnapshotError::Corrupt)?;
        if preceding > after_head / FRAME_BYTES as u64
            || following > before_tail / FRAME_BYTES as u64
            || (after_head == 0) != (preceding == 0)
            || (before_tail == 0) != (following == 0)
        {
            return Err(SnapshotError::Corrupt);
        }
        Ok(())
    }

    /// Copy a contiguous pending prefix, keeping originals resident. The batch
    /// stops at the first read's tail, at an overwritten next frame, or on read
    /// contention after a nonempty prefix. It never skips a gap within a batch.
    /// Caller record limits are clamped to 10,000 and the capacity's frame limit.
    pub fn begin_batch(
        &mut self,
        max_records: usize,
        attempts: usize,
    ) -> Result<Option<Batch>, SnapshotError> {
        self.begin_batch_bounded(
            max_records,
            attempts,
            BatchBudget {
                max_bytes: usize::MAX,
                per_record_overhead: 0,
            },
        )
    }

    /// Copy only the contiguous prefix whose conservative encoded charge fits
    /// `budget`. A frame's checked length is charged before allocating/copying
    /// its payload, within the same version-validated read. The issued ticket
    /// covers exactly the copied prefix, never the next budget-exceeding frame.
    pub fn begin_batch_bounded(
        &mut self,
        max_records: usize,
        attempts: usize,
        budget: BatchBudget,
    ) -> Result<Option<Batch>, SnapshotError> {
        self.begin_batch_bounded_with_hook(max_records, attempts, budget, &mut || {})
    }

    #[cfg(test)]
    fn begin_batch_with_hook<F: FnMut()>(
        &mut self,
        max_records: usize,
        attempts: usize,
        hook: &mut F,
    ) -> Result<Option<Batch>, SnapshotError> {
        self.begin_batch_bounded_with_hook(
            max_records,
            attempts,
            BatchBudget {
                max_bytes: usize::MAX,
                per_record_overhead: 0,
            },
            hook,
        )
    }

    fn begin_batch_bounded_with_hook<F: FnMut()>(
        &mut self,
        max_records: usize,
        attempts: usize,
        mut budget: BatchBudget,
        hook: &mut F,
    ) -> Result<Option<Batch>, SnapshotError> {
        if self.outstanding.is_some() {
            return Err(SnapshotError::OutstandingBatch);
        }
        if max_records == 0 {
            return Err(SnapshotError::InvalidBatchSize);
        }
        let limit = max_records
            .min(MAX_BATCH_RECORDS)
            .min(self.shared.bytes.len() / FRAME_BYTES);
        let mut records = Vec::new();
        let mut next = None;
        let mut initial_tail = None;
        let mut start = (0, 0);
        for _ in 0..limit {
            let copied = match self.copy_record(next, initial_tail, attempts, budget, hook) {
                Ok(ReadResult::Record(copied)) => copied,
                Ok(ReadResult::BudgetExceeded) if !records.is_empty() => break,
                Ok(ReadResult::BudgetExceeded) => return Err(SnapshotError::BudgetTooSmall),
                Ok(ReadResult::Empty) => break,
                Ok(ReadResult::Evicted) | Err(SnapshotError::Busy) if !records.is_empty() => break,
                Ok(ReadResult::Evicted) => return Err(SnapshotError::Busy),
                Err(error) => return Err(error),
            };
            budget.max_bytes = budget
                .max_bytes
                .checked_sub(
                    copied
                        .record
                        .payload
                        .len()
                        .checked_add(budget.per_record_overhead)
                        .ok_or(SnapshotError::Corrupt)?,
                )
                .ok_or(SnapshotError::Corrupt)?;
            if records.is_empty() {
                start = (copied.record.offset, copied.sequence);
                initial_tail = Some(copied.snapshot_tail);
            }
            // copy_record validates sequence < tail_seq, so this cannot wrap.
            next = Some((copied.end, copied.sequence + 1));
            records.push(copied.record);
        }
        let Some((end, end_seq)) = next else {
            return Ok(None);
        };
        let range = TicketRange {
            start: start.0,
            end,
            start_seq: start.1,
            end_seq,
        };
        self.outstanding = Some(range);
        Ok(Some(Batch {
            records,
            ticket: BatchTicket {
                shared: Arc::clone(&self.shared),
                range,
            },
        }))
    }

    fn copy_record<F: FnMut()>(
        &self,
        next: Option<(u64, u64)>,
        initial_tail: Option<u64>,
        attempts: usize,
        budget: BatchBudget,
        hook: &mut F,
    ) -> Result<ReadResult, SnapshotError> {
        for _ in 0..attempts.min(MAX_SNAPSHOT_ATTEMPTS) {
            let version = self.shared.version.load(SeqCst);
            if version & 1 != 0 {
                continue;
            }
            let bounds = self.shared.bounds();
            let candidate = self.copy_candidate(bounds, next, initial_tail, budget, hook);
            if self.shared.version.load(SeqCst) == version {
                return candidate;
            }
        }
        Err(SnapshotError::Busy)
    }

    fn copy_candidate<F: FnMut()>(
        &self,
        bounds: Bounds,
        next: Option<(u64, u64)>,
        initial_tail: Option<u64>,
        budget: BatchBudget,
        hook: &mut F,
    ) -> Result<ReadResult, SnapshotError> {
        let current = self.pending_start(bounds)?;
        let (offset, sequence) = next.unwrap_or(current);
        if offset < bounds.head {
            return Ok(ReadResult::Evicted);
        }
        self.validate_position(bounds, (offset, sequence))?;
        if offset == bounds.tail || initial_tail.is_some_and(|tail| offset == tail) {
            return Ok(ReadResult::Empty);
        }
        let (end, enqueued_ms, length) = self
            .shared
            .frame(offset, bounds.tail)
            .ok_or(SnapshotError::Corrupt)?;
        if initial_tail.is_some_and(|tail| end > tail) || sequence >= bounds.tail_seq {
            return Err(SnapshotError::Corrupt);
        }
        if length
            .checked_add(budget.per_record_overhead)
            .is_none_or(|charge| charge > budget.max_bytes)
        {
            return Ok(ReadResult::BudgetExceeded);
        }
        let mut payload = Vec::with_capacity(length);
        let mut index = ((offset + FRAME_BYTES as u64) % self.shared.bytes.len() as u64) as usize;
        // Hook is private, zero-cost in production. Tests can pause a copy while
        // the producer overwrites it, then exercise the real version validation.
        hook();
        for _ in 0..length {
            payload.push(self.shared.bytes[index].load(SeqCst));
            index = (index + 1) % self.shared.bytes.len();
        }
        Ok(ReadResult::Record(Copied {
            record: Record {
                offset,
                enqueued_ms,
                payload,
            },
            sequence,
            end,
            snapshot_tail: bounds.tail,
        }))
    }

    /// Retire exactly this captured prefix after remote proof verification AND
    /// durable state persistence. No remote I/O or proof checking happens here.
    pub fn acknowledge(&mut self, ticket: BatchTicket) -> Result<(), InvalidTicket> {
        if !self.matches(&ticket) {
            return Err(InvalidTicket { ticket });
        }
        self.acknowledged = ticket.range.end;
        self.acknowledged_seq = ticket.range.end_seq;
        self.shared.acknowledged.store(self.acknowledged, SeqCst);
        self.outstanding = None;
        Ok(())
    }

    /// Retry/halt: do not acknowledge or reinsert. A subsequent snapshot sees
    /// the same surviving originals with the same offsets, or a newer prefix
    /// after overflow. The receiver must not treat release as remote success.
    pub fn release(&mut self, ticket: BatchTicket) -> Result<(), InvalidTicket> {
        if !self.matches(&ticket) {
            return Err(InvalidTicket { ticket });
        }
        self.outstanding = None;
        Ok(())
    }

    fn matches(&self, ticket: &BatchTicket) -> bool {
        Arc::ptr_eq(&self.shared, &ticket.shared) && self.outstanding == Some(ticket.range)
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use alloc::vec;
    use std::{sync::mpsc, thread, time::Duration};

    fn accepted(producer: &mut Producer, timestamp: u64, payload: &[u8]) -> (u64, u64) {
        match producer.try_append(timestamp, payload) {
            AppendOutcome::Accepted { offset, evicted } => (offset, evicted),
            result => panic!("append failed: {result:?}"),
        }
    }

    fn take(receiver: &mut Receiver, count: usize) -> Batch {
        receiver.begin_batch(count, 4).unwrap().unwrap()
    }

    fn payloads(batch: &Batch) -> Vec<&[u8]> {
        batch
            .records
            .iter()
            .map(|record| record.payload.as_slice())
            .collect()
    }

    #[test]
    fn capacity_validation_and_empty_observation() {
        for capacity in [0, FRAME_BYTES - 1, MAX_CAPACITY_BYTES + 1, usize::MAX] {
            assert!(matches!(
                channel(capacity),
                Err(CreateError::InvalidCapacity)
            ));
        }
        let (_, mut receiver) = channel(FRAME_BYTES).unwrap();
        assert_eq!(
            receiver.pending_info(1).unwrap(),
            PendingInfo {
                records: 0,
                bytes: 0,
                oldest_enqueued_ms: None,
                dropped_total: 0,
                exhausted: false,
            }
        );
        assert!(receiver.begin_batch(1, 1).unwrap().is_none());
        assert!(matches!(
            receiver.begin_batch(0, 1),
            Err(SnapshotError::InvalidBatchSize)
        ));
        assert!(matches!(
            receiver.begin_batch(1, 0),
            Err(SnapshotError::Busy)
        ));
        assert_eq!(receiver.pending_info(0), Err(SnapshotError::Busy));
    }

    #[test]
    fn headers_payloads_fifo_and_age_are_charged_exactly_once() {
        let (mut producer, mut receiver) = channel(100).unwrap();
        assert_eq!(accepted(&mut producer, 10, b"first"), (0, 0));
        assert_eq!(accepted(&mut producer, 20, b""), (21, 0));
        assert_eq!(accepted(&mut producer, 30, b"third"), (37, 0));
        let info = receiver.pending_info(1).unwrap();
        assert_eq!((info.bytes, info.records), (58, 3));
        assert_eq!(info.oldest_age_ms(5), Some(0));
        assert_eq!(info.oldest_age_ms(50), Some(40));
        let batch = take(&mut receiver, usize::MAX);
        assert_eq!(payloads(&batch), vec![b"first".as_slice(), b"", b"third"]);
        assert_eq!(
            batch
                .records
                .iter()
                .map(|r| (r.offset, r.enqueued_ms))
                .collect::<Vec<_>>(),
            vec![(0, 10), (21, 20), (37, 30)]
        );
        assert_eq!(receiver.pending_info(1).unwrap(), info); // In-flight originals stay charged.
        receiver.acknowledge(batch.ticket).unwrap();
        let empty = receiver.pending_info(1).unwrap();
        assert_eq!(
            (empty.records, empty.bytes, empty.oldest_age_ms(99)),
            (0, 0, None)
        );
        assert!(receiver.begin_batch(100, 1).unwrap().is_none());
        assert_eq!(accepted(&mut producer, 99, b"new"), (58, 0));
        assert_eq!(receiver.pending_info(1).unwrap().dropped_total, 0);
    }

    #[test]
    fn complete_headers_and_payloads_wrap_without_padding_waste() {
        let (mut producer, mut receiver) = channel(37).unwrap();
        for i in 0u8..100 {
            let length = usize::from(i) % 22;
            let bytes = vec![i; length];
            let offset = accepted(&mut producer, u64::from(i), &bytes).0;
            let batch = take(&mut receiver, 1);
            assert_eq!(
                batch.records[0],
                Record {
                    offset,
                    enqueued_ms: u64::from(i),
                    payload: bytes
                }
            );
            receiver.acknowledge(batch.ticket).unwrap();
        }
        assert_eq!(receiver.pending_info(1).unwrap().dropped_total, 0);
    }

    #[test]
    fn scatter_prefix_and_jsonl_are_one_bounded_coherent_frame() {
        let prefix = 0x1234_5678_9abc_def0u64.to_le_bytes();
        let jsonl = b"{record}";
        let (mut p, mut r) = channel(FRAME_BYTES + prefix.len() + jsonl.len()).unwrap();
        for time in 0..100 {
            assert!(matches!(
                p.try_append_parts(time, &prefix, jsonl),
                AppendOutcome::Accepted { .. }
            ));
            let batch = take(&mut r, 1);
            assert_eq!(&batch.records[0].payload[..8], &prefix);
            assert_eq!(&batch.records[0].payload[8..], jsonl);
            assert_eq!(
                r.pending_info(1).unwrap().bytes,
                FRAME_BYTES + prefix.len() + jsonl.len()
            );
            r.acknowledge(batch.ticket).unwrap();
        }
        assert_eq!(
            p.try_append_parts(100, &prefix, &[0; MAX_PAYLOAD_BYTES]),
            AppendOutcome::TooLarge
        );
        assert_eq!(r.pending_info(1).unwrap().dropped_total, 0);
    }

    #[test]
    fn variable_sized_overflow_evicts_exact_oldest_whole_frames() {
        let (mut producer, mut receiver) = channel(65).unwrap();
        accepted(&mut producer, 1, b"1"); // 17
        accepted(&mut producer, 2, b"22"); // 18
        accepted(&mut producer, 3, b"333"); // 19: 54 total
        assert_eq!(accepted(&mut producer, 4, b"44444444444444"), (54, 2)); // +30: must retire 35.
        let info = receiver.pending_info(1).unwrap();
        assert_eq!(
            (
                info.bytes,
                info.records,
                info.dropped_total,
                info.oldest_enqueued_ms
            ),
            (49, 2, 2, Some(3))
        );
        let batch = take(&mut receiver, 100);
        assert_eq!(payloads(&batch), vec![b"333".as_slice(), b"44444444444444"]);
    }

    #[test]
    fn oversized_rejection_does_not_evict_or_even_reclaim_acknowledged_frames() {
        let (mut producer, mut receiver) = channel(32).unwrap();
        accepted(&mut producer, 1, b"old");
        let before = receiver.pending_info(1).unwrap();
        assert_eq!(producer.try_append(2, &[0; 17]), AppendOutcome::TooLarge);
        assert_eq!(
            producer.try_append(2, &[0; MAX_PAYLOAD_BYTES + 1]),
            AppendOutcome::TooLarge
        );
        assert_eq!(receiver.pending_info(1).unwrap(), before);
        let batch = take(&mut receiver, 1);
        receiver.acknowledge(batch.ticket).unwrap();
        assert_eq!(producer.try_append(3, &[0; 17]), AppendOutcome::TooLarge);
        assert_eq!(producer.bounds.head, 0);
        assert_eq!(accepted(&mut producer, 4, b"new"), (19, 0));
        assert_eq!(payloads(&take(&mut receiver, 1)), vec![b"new".as_slice()]);
    }

    #[test]
    fn maximum_payload_and_zero_payload_frames_are_supported() {
        let (mut producer, mut receiver) = channel(MAX_PAYLOAD_BYTES + FRAME_BYTES).unwrap();
        let bytes = [77; MAX_PAYLOAD_BYTES];
        accepted(&mut producer, u64::MAX, &bytes);
        let batch = take(&mut receiver, 1);
        assert_eq!(batch.records[0].payload, bytes);
        assert_eq!(batch.records[0].enqueued_ms, u64::MAX);
        receiver.release(batch.ticket).unwrap();
        assert_eq!(accepted(&mut producer, 0, &[]).1, 1);
        let (mut producer, mut receiver) = channel(FRAME_BYTES).unwrap();
        accepted(&mut producer, 1, &[]);
        assert_eq!(accepted(&mut producer, 2, &[]).1, 1);
        assert!(take(&mut receiver, 1).records[0].payload.is_empty());
    }

    #[test]
    fn partial_ack_reclaims_only_copied_prefix_without_false_drops() {
        let (mut producer, mut receiver) = channel(60).unwrap();
        for n in 1..=3 {
            accepted(&mut producer, n, &[n as u8; 4]);
        }
        let batch = take(&mut receiver, 1);
        receiver.acknowledge(batch.ticket).unwrap();
        assert_eq!(accepted(&mut producer, 4, &[4; 4]).1, 0);
        assert_eq!(receiver.pending_info(1).unwrap().records, 3);
        let batch = take(&mut receiver, 10);
        assert_eq!(
            batch
                .records
                .iter()
                .map(|r| r.enqueued_ms)
                .collect::<Vec<_>>(),
            vec![2, 3, 4]
        );
        assert_eq!(receiver.pending_info(1).unwrap().dropped_total, 0);
    }

    #[test]
    fn release_retry_preserves_identity_and_never_resurrects_evictions() {
        let (mut producer, mut receiver) = channel(60).unwrap();
        for n in 1..=3 {
            accepted(&mut producer, n, &[n as u8; 4]);
        }
        let batch = take(&mut receiver, 2);
        let identities = batch.records.iter().map(|r| r.offset).collect::<Vec<_>>();
        receiver.release(batch.ticket).unwrap();
        let retry = take(&mut receiver, 2);
        assert_eq!(
            retry.records.iter().map(|r| r.offset).collect::<Vec<_>>(),
            identities
        );
        assert_eq!(accepted(&mut producer, 4, &[4; 4]).1, 1);
        receiver.release(retry.ticket).unwrap();
        let retry = take(&mut receiver, 3);
        assert_eq!(
            retry.records.iter().map(|r| r.offset).collect::<Vec<_>>(),
            vec![20, 40, 60]
        );
        assert_eq!(receiver.pending_info(1).unwrap().bytes, 60);
        receiver.release(retry.ticket).unwrap(); // Halt has exactly the same reservoir operation.
        assert_eq!(receiver.pending_info(1).unwrap().records, 3);
    }

    #[test]
    fn successful_copy_can_be_acknowledged_after_original_was_evicted() {
        let (mut producer, mut receiver) = channel(40).unwrap();
        accepted(&mut producer, 1, &[1; 4]);
        accepted(&mut producer, 2, &[2; 4]);
        let batch = take(&mut receiver, 2);
        accepted(&mut producer, 3, &[3; 4]);
        accepted(&mut producer, 4, &[4; 4]);
        receiver.acknowledge(batch.ticket).unwrap();
        let info = receiver.pending_info(1).unwrap();
        assert_eq!((info.records, info.bytes, info.dropped_total), (2, 40, 2));
        let batch = take(&mut receiver, 2);
        assert_eq!(
            batch.records.iter().map(|r| r.offset).collect::<Vec<_>>(),
            vec![40, 60]
        );
    }

    #[test]
    fn tickets_are_exclusive_and_bound_to_their_channel() {
        let (mut producer, mut receiver) = channel(32).unwrap();
        let (mut other_producer, mut other_receiver) = channel(32).unwrap();
        accepted(&mut producer, 1, b"a");
        accepted(&mut other_producer, 1, b"a");
        let batch = take(&mut receiver, 1);
        let other_batch = take(&mut other_receiver, 1);
        assert!(matches!(
            receiver.begin_batch(1, 1),
            Err(SnapshotError::OutstandingBatch)
        ));
        let wrong = receiver.acknowledge(other_batch.ticket).unwrap_err();
        assert_eq!(receiver.pending_info(1).unwrap().records, 1);
        other_receiver.release(wrong.ticket).unwrap();
        let other_batch = take(&mut other_receiver, 1);
        let wrong = receiver.release(other_batch.ticket).unwrap_err();
        other_receiver.acknowledge(wrong.ticket).unwrap();
        receiver.acknowledge(batch.ticket).unwrap();
        assert!(receiver.begin_batch(1, 1).unwrap().is_none());
    }

    #[test]
    fn forged_ticket_range_cannot_advance_acknowledgement() {
        let (mut producer, mut receiver) = channel(64).unwrap();
        accepted(&mut producer, 1, b"a");
        let mut batch = take(&mut receiver, 1);
        let authentic = batch.ticket.range;
        batch.ticket.range.end = u64::MAX;
        let wrong = receiver.acknowledge(batch.ticket).unwrap_err();
        assert_eq!(receiver.acknowledged, 0);
        let mut ticket = wrong.ticket;
        ticket.range = authentic;
        receiver.acknowledge(ticket).unwrap();
    }

    fn set_empty_position(producer: &mut Producer, offset: u64, sequence: u64) {
        producer.bounds = Bounds {
            head: offset,
            tail: offset,
            head_seq: sequence,
            tail_seq: sequence,
        };
        producer.shared.head.store(offset, SeqCst);
        producer.shared.tail.store(offset, SeqCst);
        producer.shared.head_seq.store(sequence, SeqCst);
        producer.shared.tail_seq.store(sequence, SeqCst);
    }

    fn assert_exhausted_but_drainable(
        producer: &mut Producer,
        receiver: &mut Receiver,
        payload: &[u8],
    ) {
        assert_eq!(producer.try_append(2, b""), AppendOutcome::Exhausted);
        let before = receiver.pending_info(1).unwrap();
        assert!(before.exhausted);
        let batch = take(receiver, 1);
        assert_eq!(batch.records[0].payload, payload);
        receiver.acknowledge(batch.ticket).unwrap();
        assert_eq!(receiver.pending_info(1).unwrap().records, 0);
        assert!(receiver.begin_batch(1, 1).unwrap().is_none());
        assert_eq!(producer.try_append(3, b""), AppendOutcome::Exhausted);
    }

    #[test]
    fn publication_counter_never_wraps_and_exhaustion_does_not_trap_old_data() {
        let (mut producer, mut receiver) = channel(64).unwrap();
        producer.version = u64::MAX - 3;
        producer.shared.version.store(producer.version, SeqCst);
        accepted(&mut producer, 1, b"last");
        assert_eq!(producer.version, u64::MAX - 1);
        assert_exhausted_but_drainable(&mut producer, &mut receiver, b"last");
        assert_eq!(producer.shared.version.load(SeqCst), u64::MAX - 1);
    }

    #[test]
    fn absolute_cursor_and_record_counters_never_wrap() {
        let (mut producer, mut receiver) = channel(64).unwrap();
        set_empty_position(&mut producer, u64::MAX - 20, 0);
        accepted(&mut producer, 1, b"last");
        assert_eq!(producer.bounds.tail, u64::MAX);
        assert_exhausted_but_drainable(&mut producer, &mut receiver, b"last");
        let (mut producer, mut receiver) = channel(64).unwrap();
        set_empty_position(&mut producer, 0, u64::MAX - 1);
        accepted(&mut producer, 1, b"last");
        assert_exhausted_but_drainable(&mut producer, &mut receiver, b"last");
    }

    #[test]
    fn eviction_counter_exhaustion_does_not_apply_a_partial_retirement_plan() {
        let (mut producer, mut receiver) = channel(20).unwrap();
        accepted(&mut producer, 1, b"last");
        producer.dropped = u64::MAX;
        producer.shared.dropped.store(u64::MAX, SeqCst);
        assert_exhausted_but_drainable(&mut producer, &mut receiver, b"last");
        assert_eq!(producer.bounds.head, 0);
    }

    #[test]
    fn bad_concurrent_bounds_and_header_lengths_fail_closed_without_large_copies() {
        let (mut producer, mut receiver) = channel(32).unwrap();
        accepted(&mut producer, 1, b"valid");
        producer.shared.write_bytes(0, &u64::MAX.to_le_bytes());
        assert_eq!(receiver.pending_info(1), Err(SnapshotError::Corrupt));
        assert!(matches!(
            receiver.begin_batch(1, 1),
            Err(SnapshotError::Corrupt)
        ));
        producer.shared.write_bytes(0, &5u64.to_le_bytes());
        producer.shared.tail.store(u64::MAX, SeqCst);
        assert!(matches!(
            receiver.begin_batch(1, 1),
            Err(SnapshotError::Corrupt)
        ));
        producer.shared.tail.store(21, SeqCst);
        producer.shared.head_seq.store(2, SeqCst);
        assert_eq!(receiver.pending_info(1), Err(SnapshotError::Corrupt));
    }

    #[test]
    fn malformed_acknowledgement_boundary_cannot_discard_a_partial_frame() {
        let (mut producer, mut receiver) = channel(32).unwrap();
        accepted(&mut producer, 1, b"valid");
        producer.shared.acknowledged.store(1, SeqCst);
        assert_eq!(producer.try_append(2, b"new"), AppendOutcome::Corrupt);
        producer.shared.acknowledged.store(u64::MAX, SeqCst);
        assert_eq!(producer.try_append(2, b"new"), AppendOutcome::Corrupt);
        assert_eq!(payloads(&take(&mut receiver, 1)), vec![b"valid".as_slice()]);
    }

    #[test]
    fn paused_odd_publication_returns_bounded_busy_even_with_unbounded_attempt_request() {
        let (producer, mut receiver) = channel(32).unwrap();
        producer.shared.version.store(1, SeqCst);
        assert_eq!(receiver.pending_info(usize::MAX), Err(SnapshotError::Busy));
        assert!(matches!(
            receiver.begin_batch(1, usize::MAX),
            Err(SnapshotError::Busy)
        ));
    }

    #[test]
    fn bounded_batch_copies_only_fitting_prefix_and_ack_never_skips_next_record() {
        let (mut producer, mut receiver) = channel(128).unwrap();
        for bytes in [b"abc".as_slice(), b"defg", b"h"] {
            accepted(&mut producer, 1, bytes);
        }
        let budget = BatchBudget {
            max_bytes: 11,
            per_record_overhead: 2,
        };
        let mut copies = 0;
        let first = receiver
            .begin_batch_bounded_with_hook(10, 1, budget, &mut || copies += 1)
            .unwrap()
            .unwrap();
        assert_eq!(copies, 2); // Budget-exceeding third payload is not copied.
        assert_eq!(payloads(&first), vec![b"abc".as_slice(), b"defg"]);
        let offsets: Vec<_> = first.records.iter().map(|record| record.offset).collect();
        receiver.release(first.ticket).unwrap();
        let retry = receiver
            .begin_batch_bounded(10, 1, budget)
            .unwrap()
            .unwrap();
        assert_eq!(
            retry
                .records
                .iter()
                .map(|record| record.offset)
                .collect::<Vec<_>>(),
            offsets
        );
        assert_eq!(receiver.pending_info(1).unwrap().records, 3);
        receiver.acknowledge(retry.ticket).unwrap();
        assert_eq!(receiver.pending_info(1).unwrap().records, 1);
        let last = receiver
            .begin_batch_bounded(10, 1, budget)
            .unwrap()
            .unwrap();
        assert_eq!(payloads(&last), vec![b"h".as_slice()]);
        receiver.acknowledge(last.ticket).unwrap();
        assert_eq!(receiver.pending_info(1).unwrap().records, 0);
    }

    #[test]
    fn too_small_or_overflowed_charge_has_no_copy_ticket_or_retirement() {
        let (mut producer, mut receiver) = channel(64).unwrap();
        accepted(&mut producer, 0, b"abc");
        let before = receiver.pending_info(1).unwrap();
        for budget in [
            BatchBudget {
                max_bytes: 4,
                per_record_overhead: 2,
            },
            BatchBudget {
                max_bytes: usize::MAX,
                per_record_overhead: usize::MAX,
            },
        ] {
            assert!(matches!(
                receiver.begin_batch_bounded_with_hook(1, 1, budget, &mut || panic!(
                    "must reject before copying"
                )),
                Err(SnapshotError::BudgetTooSmall)
            ));
            assert!(receiver.outstanding.is_none());
            assert_eq!(receiver.pending_info(1).unwrap(), before);
        }
        assert_eq!(payloads(&take(&mut receiver, 1)), vec![b"abc".as_slice()]);
    }

    #[test]
    fn bounded_copy_revalidates_charge_and_payload_together_after_overwrite() {
        let (mut producer, mut receiver) = channel(FRAME_BYTES + 40).unwrap();
        accepted(&mut producer, 0, b"old");
        let mut copies = 0;
        let result = receiver.begin_batch_bounded_with_hook(
            1,
            2,
            BatchBudget {
                max_bytes: 10,
                per_record_overhead: 2,
            },
            &mut || {
                copies += 1;
                accepted(&mut producer, 1, &[7; 40]);
            },
        );
        assert!(matches!(result, Err(SnapshotError::BudgetTooSmall)));
        assert_eq!(copies, 1);
        assert!(receiver.outstanding.is_none());
        let batch = receiver
            .begin_batch_bounded(
                1,
                1,
                BatchBudget {
                    max_bytes: 42,
                    per_record_overhead: 2,
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(batch.records[0].payload, [7; 40]);
        assert_eq!(batch.records[0].enqueued_ms, 1);
    }

    #[test]
    fn maximum_record_is_admitted_at_exact_byte_charge() {
        let (mut producer, mut receiver) = channel(FRAME_BYTES + MAX_PAYLOAD_BYTES).unwrap();
        accepted(&mut producer, 0, &[9; MAX_PAYLOAD_BYTES]);
        let batch = receiver
            .begin_batch_bounded(
                10_000,
                1,
                BatchBudget {
                    max_bytes: MAX_PAYLOAD_BYTES + 99,
                    per_record_overhead: 99,
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(batch.records.len(), 1);
        assert_eq!(batch.records[0].payload.len(), MAX_PAYLOAD_BYTES);
        receiver.acknowledge(batch.ticket).unwrap();
        assert_eq!(receiver.pending_info(1).unwrap().records, 0);
    }

    #[test]
    fn paused_consumer_cannot_block_ten_thousand_overwriting_appends() {
        let (mut producer, mut receiver) = channel(48).unwrap();
        accepted(&mut producer, 0, &[0; 32]);
        let (copy_paused_tx, copy_paused_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        let (writes_done_tx, writes_done_rx) = mpsc::channel();
        let reader = thread::spawn(move || {
            let mut first = true;
            let result = receiver.begin_batch_with_hook(1, 1, &mut || {
                if first {
                    first = false;
                    copy_paused_tx.send(()).unwrap();
                    resume_rx.recv().unwrap();
                }
            });
            assert!(matches!(result, Err(SnapshotError::Busy)));
            receiver
        });
        copy_paused_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let writer = thread::spawn(move || {
            for n in 1u64..=10_000 {
                accepted(&mut producer, n, &[n as u8; 32]);
            }
            writes_done_tx.send(()).unwrap();
            producer
        });
        // This must arrive while the receiver is STILL deliberately paused.
        let completed_while_paused = writes_done_rx.recv_timeout(Duration::from_secs(5));
        resume_tx.send(()).unwrap();
        completed_while_paused.unwrap();
        let _producer = writer.join().unwrap();
        let mut receiver = reader.join().unwrap();
        let batch = take(&mut receiver, 1);
        assert_eq!(batch.records[0].enqueued_ms, 10_000);
        assert_eq!(batch.records[0].payload, [10_000u64 as u8; 32]);
        assert_eq!(receiver.pending_info(1).unwrap().dropped_total, 10_000);
    }

    #[test]
    fn per_record_validation_returns_prefix_instead_of_splicing_an_evicted_gap() {
        let (mut producer, mut receiver) = channel(60).unwrap();
        for n in 1..=3 {
            accepted(&mut producer, n, &[n as u8; 4]);
        }
        let mut copies = 0;
        let batch = receiver
            .begin_batch_with_hook(10, 2, &mut || {
                copies += 1;
                if copies == 2 {
                    for n in 4..=6 {
                        accepted(&mut producer, n, &[n as u8; 4]);
                    }
                }
            })
            .unwrap()
            .unwrap();
        assert_eq!(batch.records.len(), 1);
        assert_eq!(batch.records[0].offset, 0);
        receiver.acknowledge(batch.ticket).unwrap();
        let next = take(&mut receiver, 10);
        assert_eq!(
            next.records.iter().map(|r| r.offset).collect::<Vec<_>>(),
            vec![60, 80, 100]
        );
    }

    #[test]
    fn record_retries_are_bounded_and_batch_does_not_follow_a_moving_tail() {
        let (mut producer, mut receiver) = channel(500).unwrap();
        accepted(&mut producer, 1, b"one");
        let mut calls = 0;
        assert!(matches!(
            receiver.begin_batch_with_hook(10, 2, &mut || {
                calls += 1;
                accepted(&mut producer, 2, b"two");
            }),
            Err(SnapshotError::Busy)
        ));
        assert_eq!(calls, 2);
        let mut calls = 0;
        let batch = receiver
            .begin_batch_with_hook(10, 2, &mut || {
                calls += 1;
                if calls == 2 {
                    accepted(&mut producer, 3, b"later");
                }
            })
            .unwrap()
            .unwrap();
        assert_eq!(batch.records.len(), 3); // Initial tail excludes the later fourth record.
        receiver.acknowledge(batch.ticket).unwrap();
        assert_eq!(
            payloads(&take(&mut receiver, 10)),
            vec![b"later".as_slice()]
        );
    }

    #[test]
    fn concurrent_snapshots_never_mix_bytes_or_acknowledge_a_record_twice() {
        let (mut producer, mut receiver) = channel(1024).unwrap();
        let done = Arc::new(AtomicBool::new(false));
        let writer_done = Arc::clone(&done);
        let writer = thread::spawn(move || {
            for n in 0u64..20_000 {
                let mut bytes = [0; 32];
                for chunk in bytes.chunks_exact_mut(8) {
                    chunk.copy_from_slice(&n.to_le_bytes());
                }
                accepted(&mut producer, n, &bytes);
                if n % 64 == 0 {
                    thread::yield_now();
                }
            }
            writer_done.store(true, SeqCst);
            producer
        });
        let mut last = None;
        loop {
            match receiver.begin_batch(100, 4) {
                Ok(Some(batch)) => {
                    for record in &batch.records {
                        assert!(last.is_none_or(|offset| record.offset > offset));
                        for chunk in record.payload.chunks_exact(8) {
                            assert_eq!(chunk, record.enqueued_ms.to_le_bytes());
                        }
                        last = Some(record.offset);
                    }
                    receiver.acknowledge(batch.ticket).unwrap();
                }
                Ok(None) if done.load(SeqCst) => break,
                Ok(None) | Err(SnapshotError::Busy) => thread::yield_now(),
                other => panic!("unexpected snapshot result {other:?}"),
            }
        }
        writer.join().unwrap();
        assert!(last.is_some());
        assert_eq!(receiver.pending_info(1).unwrap().records, 0);
    }

    /// Exhaust all 5^6 bounded operation histories against a separate FIFO
    /// oracle, running the actual channel methods. This is a functional model
    /// check, not an exhaustive concurrency/machine-memory-model proof; the
    /// deliberately paused-copy and threaded tests exercise those boundaries.
    #[test]
    fn bounded_operation_histories_match_fifo_oracle() {
        use alloc::collections::VecDeque;

        const CAPACITY: usize = 40;
        for history in 0..5usize.pow(6) {
            let (mut producer, mut receiver) = channel(CAPACITY).unwrap();
            let mut pending = VecDeque::<Record>::new();
            let mut outstanding: Option<Batch> = None;
            let mut bytes = 0;
            let mut next_offset = 0;
            let mut dropped = 0;
            let mut choices = history;
            for step in 0..6u64 {
                match choices % 5 {
                    0 => {
                        let payload = vec![step as u8; 1 + step as usize];
                        let needed = FRAME_BYTES + payload.len();
                        let mut evicted = 0;
                        while bytes + needed > CAPACITY {
                            let old = pending.pop_front().unwrap();
                            bytes -= FRAME_BYTES + old.payload.len();
                            dropped += 1;
                            evicted += 1;
                        }
                        assert_eq!(
                            producer.try_append(step, &payload),
                            AppendOutcome::Accepted {
                                offset: next_offset,
                                evicted
                            }
                        );
                        pending.push_back(Record {
                            offset: next_offset,
                            enqueued_ms: step,
                            payload,
                        });
                        next_offset += needed as u64;
                        bytes += needed;
                    }
                    1 if outstanding.is_none() => {
                        let limit = 1 + step as usize % 2;
                        outstanding = receiver.begin_batch(limit, 1).unwrap();
                        if let Some(batch) = &outstanding {
                            assert_eq!(batch.records.len(), pending.len().min(limit));
                            for (actual, expected) in batch.records.iter().zip(&pending) {
                                assert_eq!(actual, expected);
                            }
                        } else {
                            assert!(pending.is_empty());
                        }
                    }
                    2 => {
                        if let Some(batch) = outstanding.take() {
                            let last = batch.records.last().unwrap().offset;
                            while pending.front().is_some_and(|record| record.offset <= last) {
                                let old = pending.pop_front().unwrap();
                                bytes -= FRAME_BYTES + old.payload.len();
                            }
                            receiver.acknowledge(batch.ticket).unwrap();
                        }
                    }
                    3 => {
                        if let Some(batch) = outstanding.take() {
                            receiver.release(batch.ticket).unwrap();
                        }
                    }
                    4 => assert_eq!(
                        producer.try_append(step, &[0; CAPACITY]),
                        AppendOutcome::TooLarge
                    ),
                    _ => {}
                }
                choices /= 5;
                let info = receiver.pending_info(1).unwrap();
                assert_eq!(info.records as usize, pending.len(), "history {history}");
                assert_eq!(info.bytes, bytes, "history {history}");
                assert_eq!(info.dropped_total, dropped, "history {history}");
                assert_eq!(
                    info.oldest_enqueued_ms,
                    pending.front().map(|record| record.enqueued_ms)
                );
                assert!(!info.exhausted);
            }
        }
    }
}
