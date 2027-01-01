// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Allocation-free committed-record adapter for the single SPSC producer.

use smallaios_audit_export::handoff::{AppendOutcome, Producer};
use smallaios_mgmt::audit::{
    AuditAction, AuditRecord, CommittedRecordSubscriber, AUDIT_RING_RECORD_BUDGET_BYTES,
};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// Control/status shared with the worker. Halting never affects the local
/// JSONL commit; it merely prevents new records from entering this exporter.
pub(super) struct TapControl {
    accepting: AtomicBool,
    rejected: AtomicU64,
}

impl TapControl {
    /// Stop future admission checks. This is not a quiescence barrier: a
    /// callback that already observed `true` may finish its append. Lifecycle
    /// shutdown must detach under the ring's serialization and stop dispatch
    /// from the old channel before installing another producer/worker pair.
    pub(super) fn stop(&self) {
        self.accepting.store(false, Ordering::Release);
    }

    pub(super) fn rejected(&self) -> u64 {
        self.rejected.load(Ordering::Relaxed)
    }
}

pub(super) struct AuditTap {
    producer: Producer,
    include: Vec<String>,
    exclude: Vec<String>,
    clock: Instant,
    control: Arc<TapControl>,
}

impl AuditTap {
    /// Prepared policy vectors are swapped only under the existing Ring's
    /// management serialization. The producer callback never takes a new lock.
    pub(super) fn set_filters(&mut self, include: Vec<String>, exclude: Vec<String>) {
        self.include = include;
        self.exclude = exclude;
    }

    pub(super) fn new(
        producer: Producer,
        include: Vec<String>,
        exclude: Vec<String>,
        clock: Instant,
    ) -> (Self, Arc<TapControl>) {
        let control = Arc::new(TapControl {
            accepting: AtomicBool::new(true),
            rejected: AtomicU64::new(0),
        });
        (
            Self {
                producer,
                include,
                exclude,
                clock,
                control: Arc::clone(&control),
            },
            control,
        )
    }
}

impl CommittedRecordSubscriber for AuditTap {
    fn try_enqueue(&mut self, record: &AuditRecord, canonical_jsonl: &[u8], ordinal: u64) -> bool {
        if !self.control.accepting.load(Ordering::Acquire)
            || (!self.include.is_empty()
                && !self
                    .include
                    .iter()
                    .any(|s| action_matches(&record.action, s)))
            || self
                .exclude
                .iter()
                .any(|s| action_matches(&record.action, s))
        {
            return false;
        }
        let now_ms = self.clock.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let outcome = if ordinal == 0 || canonical_jsonl.len() > AUDIT_RING_RECORD_BUDGET_BYTES {
            AppendOutcome::TooLarge
        } else {
            self.producer
                .try_append_parts(now_ms, &ordinal.to_le_bytes(), canonical_jsonl)
        };
        match outcome {
            AppendOutcome::Accepted { .. } => true,
            _ => {
                // Sole producer writes this counter, so saturation needs no
                // compare/exchange loop. Only the worker reads it.
                let old = self.control.rejected.load(Ordering::Relaxed);
                self.control
                    .rejected
                    .store(old.saturating_add(1), Ordering::Relaxed);
                false
            }
        }
    }
}

/// Exact `AuditAction::render` matching without allocating the rendered name.
fn action_matches(action: &AuditAction, candidate: &str) -> bool {
    let name = match action {
        AuditAction::AuthLogin => "auth_login",
        AuditAction::AuthLogout => "auth_logout",
        AuditAction::AutoLogout => "auto_logout",
        AuditAction::AuthCreateUser => "auth_create_user",
        AuditAction::AuthChangePassword => "auth_change_password",
        AuditAction::FirstbootComplete => "firstboot_complete",
        AuditAction::AuditChainCommitted => "audit_chain_committed",
        AuditAction::Checkpoint => "checkpoint",
        AuditAction::Deny(s) => return candidate.strip_prefix("DENY:") == Some(s.as_str()),
        AuditAction::DenyBurst { .. } => "DENY_BURST",
        AuditAction::ConfigWrite { .. } => "config_write",
        AuditAction::ModelLoad { .. } => "model_load",
        AuditAction::Custom(s) => s,
        AuditAction::CustomWithExtra { name, .. } => name,
    };
    candidate == name
}

#[cfg(test)]
mod tests {
    use super::super::{config_surface, local_audit};
    use super::*;
    use smallaios_audit_export::{config::Config, handoff};
    use smallaios_mgmt::audit::{AuditSurface, JsonValue};

    fn record(action: AuditAction) -> AuditRecord {
        let mut r = config_surface::record(
            12,
            "root:test@tty".into(),
            action,
            JsonValue::Null,
            JsonValue::Null,
            0,
        );
        r.surface = AuditSurface::Kernel;
        r
    }

    #[test]
    fn filtering_matches_every_action_without_rendering_on_hot_path() {
        for action in [
            AuditAction::AuthLogin,
            AuditAction::AuthLogout,
            AuditAction::AutoLogout,
            AuditAction::AuthCreateUser,
            AuditAction::AuthChangePassword,
            AuditAction::FirstbootComplete,
            AuditAction::AuditChainCommitted,
            AuditAction::Checkpoint,
            AuditAction::Deny("power_off".into()),
            AuditAction::DenyBurst { count: 3 },
            AuditAction::ConfigWrite { path: "x".into() },
            AuditAction::ModelLoad { name: "m".into() },
            AuditAction::Custom("audit_export_attempt".into()),
        ] {
            assert!(action_matches(&action, &action.render()));
            assert!(!action_matches(
                &action,
                &format!("{}extra", action.render())
            ));
            assert!(!action_matches(&action, ""));
        }
    }

    #[test]
    fn real_local_chain_retains_excluded_self_record_but_handoff_does_not() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("audit/log.jsonl");
        let mut ring = local_audit::open(&path).unwrap();
        let (producer, mut receiver) = handoff::channel(4096).unwrap();
        let cfg = Config::default();
        let (tap, control) = AuditTap::new(
            producer,
            cfg.include_actions,
            cfg.exclude_actions,
            Instant::now(),
        );
        ring.set_subscriber(Box::new(tap));
        let self_head = ring
            .append(record(AuditAction::Custom("audit_export_attempt".into())))
            .unwrap();
        ring.append(record(AuditAction::AuthLogin)).unwrap();
        assert_eq!(ring.latest().unwrap().prev_hash, self_head);
        let expected = ring.latest().unwrap().to_jsonl();
        ring.flush_now().unwrap();
        let batch = receiver.begin_batch(10, 3).unwrap().unwrap();
        assert_eq!(batch.records.len(), 1);
        assert_eq!(&batch.records[0].payload[..8], &2u64.to_le_bytes());
        assert_eq!(&batch.records[0].payload[8..], expected.as_bytes());
        receiver.acknowledge(batch.ticket).unwrap();
        assert!(receiver.begin_batch(10, 3).unwrap().is_none());
        assert_eq!(control.rejected(), 0);
        let count = ring.record_count();
        let head = ring.chain_head();
        drop(ring);
        let mut restored = local_audit::open(&path).unwrap();
        assert_eq!(restored.record_count(), count);
        assert_eq!(restored.chain_head(), head);
        let lines = std::fs::read_to_string(&path).unwrap();
        assert_eq!(lines.lines().count(), 2);
        assert!(lines.contains("audit_export_attempt"));
        // A new handoff starts its byte cursor at zero, but its source ordinal
        // continues the replayed chain. Even an identical timestamp is safe.
        let (producer, mut receiver) = handoff::channel(4096).unwrap();
        let (tap, _) = AuditTap::new(producer, Vec::new(), Vec::new(), Instant::now());
        restored.set_subscriber(Box::new(tap));
        restored.append(record(AuditAction::AuthLogout)).unwrap();
        let batch = receiver.begin_batch(1, 3).unwrap().unwrap();
        assert_eq!(batch.records[0].offset, 0);
        assert_eq!(&batch.records[0].payload[..8], &3u64.to_le_bytes());
    }

    #[test]
    fn include_exclude_and_stopped_tap_do_not_change_local_commit_success() {
        let (producer, mut receiver) = handoff::channel(4096).unwrap();
        let (tap, control) = AuditTap::new(
            producer,
            vec!["auth_login".into()],
            vec!["auth_login".into()],
            Instant::now(),
        );
        let mut ring = smallaios_mgmt::audit::Ring::in_memory();
        ring.set_subscriber(Box::new(tap));
        ring.append(record(AuditAction::AuthLogin)).unwrap();
        ring.append(record(AuditAction::AuthLogout)).unwrap();
        assert!(receiver.begin_batch(10, 3).unwrap().is_none());
        control.stop();
        ring.append(record(AuditAction::AuthLogin)).unwrap();
        assert_eq!(ring.record_count(), 3);
        assert_eq!(control.rejected(), 0); // policy refusals are not overflow
    }
}
