// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Complete AuditTap callback allocation tests, not just its queue primitive.
//!
//! This module is included only by `#[cfg(test)]`. The test binary otherwise
//! uses System unchanged. Const-initialized, destructor-free thread-local Cells
//! count only the current test thread's measured region, so unrelated parallel
//! tests cannot cause false positives. Record construction, canonical JSONL
//! rendering, filters, queue allocation, clocks and assertions stay outside it.

use super::config_surface;
use super::tap::{AuditTap, TapControl};
use smallaios_audit_export::handoff::{self, Receiver, FRAME_BYTES};
use smallaios_mgmt::audit::{
    AuditAction, AuditRecord, CommittedRecordSubscriber, JsonValue, AUDIT_RING_RECORD_BUDGET_BYTES,
};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Allocations {
    alloc: usize,
    realloc: usize,
    dealloc: usize,
}

thread_local! {
    static TRACKING: Cell<bool> = const { Cell::new(false) };
    static COUNTS: Cell<Allocations> = const { Cell::new(Allocations { alloc: 0, realloc: 0, dealloc: 0 }) };
}

struct CountedSystem;

enum Operation {
    Alloc,
    Realloc,
    Dealloc,
}

fn count(operation: Operation) {
    let _ = TRACKING.try_with(|tracking| {
        if tracking.get() {
            let _ = COUNTS.try_with(|counts| {
                let mut next = counts.get();
                match operation {
                    Operation::Alloc => next.alloc = next.alloc.saturating_add(1),
                    Operation::Realloc => next.realloc = next.realloc.saturating_add(1),
                    Operation::Dealloc => next.dealloc = next.dealloc.saturating_add(1),
                }
                counts.set(next);
            });
        }
    });
}

// SAFETY: all operations preserve System's pointer/layout contract and return
// its result unchanged. Instrumentation uses only non-allocating TLS Cells and
// saturating integer arithmetic; it neither unwinds nor recursively allocates.
unsafe impl GlobalAlloc for CountedSystem {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(Operation::Alloc);
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(Operation::Alloc);
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count(Operation::Realloc);
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count(Operation::Dealloc);
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: CountedSystem = CountedSystem;

/// Reset on unwinding too, preventing one failed test from poisoning later
/// work scheduled on the same thread. The successful callback is assertion-free.
struct Measurement;

impl Drop for Measurement {
    fn drop(&mut self) {
        TRACKING.with(|tracking| tracking.set(false));
    }
}

fn measure<T>(callback: impl FnOnce() -> T) -> (T, Allocations) {
    assert!(!TRACKING.with(Cell::get), "nested allocation measurement");
    COUNTS.with(|counts| counts.set(Allocations::default()));
    TRACKING.with(|tracking| tracking.set(true));
    let measurement = Measurement;
    let result = callback();
    drop(measurement);
    (result, COUNTS.with(Cell::get))
}

fn prepared_record(action: AuditAction) -> (AuditRecord, String) {
    let record = config_surface::record(
        123,
        "root:allocation-test@tty".into(),
        action,
        JsonValue::Null,
        JsonValue::Null,
        0,
    );
    let jsonl = record.to_jsonl();
    (record, jsonl)
}

fn prepared_tap(
    capacity: usize,
    include: Vec<String>,
    exclude: Vec<String>,
) -> (AuditTap, Arc<TapControl>, Receiver) {
    let (producer, receiver) = handoff::channel(capacity).unwrap();
    let (tap, control) = AuditTap::new(producer, include, exclude, Instant::now());
    (tap, control, receiver)
}

fn assert_prefixed_payload(payload: &[u8], ordinal: u64, jsonl: &str) {
    assert_eq!(&payload[..8], &ordinal.to_le_bytes());
    assert_eq!(&payload[8..], jsonl.as_bytes());
}

#[test]
fn instrumentation_detects_alloc_realloc_and_dealloc() {
    let (_, counts) = measure(|| {
        let mut bytes = Vec::with_capacity(1);
        bytes.push(17u8);
        bytes.reserve(4096);
        std::hint::black_box(&bytes);
        drop(bytes);
    });
    assert!(counts.alloc > 0);
    assert!(counts.realloc > 0);
    assert!(counts.dealloc > 0);
}

#[test]
fn instrumentation_ignores_allocations_on_other_threads() {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

    let go = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));
    let worker_go = Arc::clone(&go);
    let worker_done = Arc::clone(&done);
    let worker = std::thread::spawn(move || {
        while !worker_go.load(SeqCst) {
            std::hint::spin_loop();
        }
        let bytes = vec![9u8; 8192];
        std::hint::black_box(&bytes);
        drop(bytes);
        worker_done.store(true, SeqCst);
    });
    let (_, counts) = measure(|| {
        go.store(true, SeqCst);
        while !done.load(SeqCst) {
            std::hint::spin_loop();
        }
    });
    worker.join().unwrap();
    assert_eq!(counts, Allocations::default());
}

#[test]
fn disabled_runtime_gate_allocates_nothing_and_leaves_hostile_resources_untouched() {
    use super::lifecycle::Running;
    use super::local_audit;
    use smallaios_audit_export::config::Config;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::sync::Mutex;

    // D21 permits a bounded configuration read/parse. Prepare every owned
    // input before measuring the disabled lifecycle gate, not that parser.
    let dir = tempfile::TempDir::new().unwrap();
    let data = dir.path().join("data");
    fs::create_dir(&data).unwrap();
    let identity = data.join("system.toml");
    fs::write(&identity, b"malformed = [").unwrap();
    let hostile_target = data.join("must-not-be-created");
    let paths = [data.join("token"), data.join("state"), data.join("trust")];
    for path in &paths {
        symlink(&hostile_target, path).unwrap();
    }
    let config = Config {
        enabled: false,
        endpoint: "invalid endpoint".into(),
        buffer_bytes: usize::MAX,
        token_path: paths[0].display().to_string(),
        state_path: paths[1].display().to_string(),
        trust_store_path: paths[2].display().to_string(),
        ..Config::default()
    };
    let ring = Arc::new(Mutex::new(
        local_audit::open(&dir.path().join("local/log.jsonl")).unwrap(),
    ));
    let owners = Arc::strong_count(&ring);

    let (result, counts) = measure(|| Running::start_if_enabled(&config, &data, &ring));

    assert!(result.unwrap().is_none());
    assert_eq!(counts, Allocations::default());
    assert_eq!(Arc::strong_count(&ring), owners);
    let mut guard = local_audit::lock(&ring).unwrap();
    assert!(guard.remove_subscriber().is_none());
    assert_eq!(guard.record_count(), 0);
    drop(guard);
    for path in &paths {
        assert!(fs::symlink_metadata(path).unwrap().file_type().is_symlink());
        assert_eq!(fs::read_link(path).unwrap(), hostile_target);
    }
    assert!(!hostile_target.exists());
    assert_eq!(fs::read(&identity).unwrap(), b"malformed = [");
    assert_eq!(fs::read_dir(&data).unwrap().count(), 4);
    assert_eq!(
        fs::metadata(dir.path().join("local/log.jsonl"))
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn complete_callback_include_and_exclude_are_allocation_free_for_every_action() {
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
        AuditAction::ConfigWrite {
            path: "metrics.interval".into(),
        },
        AuditAction::ModelLoad {
            name: "test.onnx".into(),
        },
        AuditAction::Custom("audit_export_attempt".into()),
        AuditAction::CustomWithExtra {
            name: "audit_export_overflow".into(),
            extra: [(
                "dropped".into(),
                smallaios_mgmt::audit::JsonValue::UInt(u64::MAX),
            )]
            .into(),
        },
    ] {
        let (record, jsonl) = prepared_record(action);
        let name = record.action.render(); // Deliberately OUTSIDE measurement.
        let (mut included, include_control, mut include_receiver) = prepared_tap(
            4096,
            vec!["not_this_action".into(), name.clone()],
            vec!["also_not_this_action".into()],
        );
        let (mut excluded, exclude_control, exclude_receiver) = prepared_tap(
            4096,
            vec![name.clone()],
            vec!["not_this_action".into(), name.clone()],
        );
        let (mut mismatch, mismatch_control, mismatch_receiver) =
            prepared_tap(4096, vec![format!("{name}_suffix")], vec![]);
        let (outcomes, counts) = measure(|| {
            [
                included.try_enqueue(&record, jsonl.as_bytes(), 1),
                excluded.try_enqueue(&record, jsonl.as_bytes(), 1),
                mismatch.try_enqueue(&record, jsonl.as_bytes(), 1),
            ]
        });
        assert_eq!(outcomes, [true, false, false], "{name}");
        assert_eq!(counts, Allocations::default(), "{name}");
        assert_eq!(include_control.rejected(), 0);
        assert_eq!(exclude_control.rejected(), 0);
        assert_eq!(mismatch_control.rejected(), 0);
        let batch = include_receiver.begin_batch(1, 1).unwrap().unwrap();
        assert_prefixed_payload(&batch.records[0].payload, 1, &jsonl);
        assert_eq!(exclude_receiver.pending_info(1).unwrap().records, 0);
        assert_eq!(mismatch_receiver.pending_info(1).unwrap().records, 0);
    }
}

#[test]
fn complete_callback_deny_name_matching_is_exact_and_allocation_free() {
    let (record, jsonl) = prepared_record(AuditAction::Deny("power_off".into()));
    for (candidate, expected) in [
        ("power_off", false),
        ("DENY:power", false),
        ("DENY:power_off_suffix", false),
        ("deny:power_off", false),
        ("DENY:power_off", true),
    ] {
        let (mut tap, control, receiver) = prepared_tap(4096, vec![candidate.into()], vec![]);
        let (accepted, counts) = measure(|| tap.try_enqueue(&record, jsonl.as_bytes(), 1));
        assert_eq!(accepted, expected, "{candidate}");
        assert_eq!(counts, Allocations::default(), "{candidate}");
        assert_eq!(control.rejected(), 0);
        assert_eq!(
            receiver.pending_info(1).unwrap().records,
            u64::from(expected)
        );
    }
}

#[test]
fn complete_callback_ten_thousand_full_buffer_overwrites_and_ack_reclaim_allocate_nothing() {
    let (record, jsonl) = prepared_record(AuditAction::AuthLogin);
    let capacity = FRAME_BYTES + 8 + jsonl.len(); // Frame plus ordinal and JSONL.
    let (mut tap, control, mut receiver) = prepared_tap(capacity, vec![], vec![]);
    let (accepted, counts) = measure(|| {
        let mut accepted = 0usize;
        for ordinal in 1..=10_000 {
            accepted += usize::from(tap.try_enqueue(&record, jsonl.as_bytes(), ordinal));
        }
        accepted
    });
    assert_eq!(accepted, 10_000);
    assert_eq!(counts, Allocations::default());
    assert_eq!(control.rejected(), 0);
    let info = receiver.pending_info(1).unwrap();
    assert_eq!(
        (info.records, info.bytes, info.dropped_total),
        (1, capacity, 9999)
    );
    let batch = receiver.begin_batch(1, 1).unwrap().unwrap();
    assert_prefixed_payload(&batch.records[0].payload, 10_000, &jsonl);
    receiver.acknowledge(batch.ticket).unwrap();
    let (accepted, counts) = measure(|| tap.try_enqueue(&record, jsonl.as_bytes(), 10_001));
    assert!(accepted);
    assert_eq!(counts, Allocations::default());
    assert_eq!(receiver.pending_info(1).unwrap().dropped_total, 9999);
}

#[test]
fn complete_callback_stopped_tap_is_allocation_free_and_preserves_pending_records() {
    let (record, jsonl) = prepared_record(AuditAction::Custom("audit_export_attempt".into()));
    let (mut tap, control, receiver) = prepared_tap(4096, vec![], vec![]);
    assert!(tap.try_enqueue(&record, jsonl.as_bytes(), 1));
    let before = receiver.pending_info(1).unwrap();
    control.stop();
    let (accepted, counts) = measure(|| tap.try_enqueue(&record, jsonl.as_bytes(), 2));
    assert!(!accepted);
    assert_eq!(counts, Allocations::default());
    assert_eq!(control.rejected(), 0);
    assert_eq!(receiver.pending_info(1).unwrap(), before);
}

#[test]
fn complete_callback_oversized_rejections_allocate_nothing_and_do_not_evict() {
    let (record, jsonl) = prepared_record(AuditAction::AuthLogin);
    let capacity = FRAME_BYTES + 8 + jsonl.len();
    let (mut tap, control, mut receiver) = prepared_tap(capacity, vec![], vec![]);
    assert!(tap.try_enqueue(&record, jsonl.as_bytes(), 1));
    let before = receiver.pending_info(1).unwrap();
    let per_channel_oversize = vec![b'x'; jsonl.len() + 1];
    let absolute_oversize = vec![b'x'; AUDIT_RING_RECORD_BUDGET_BYTES + 1];
    let (outcomes, counts) = measure(|| {
        [
            tap.try_enqueue(&record, &per_channel_oversize, 2),
            tap.try_enqueue(&record, &absolute_oversize, 3),
        ]
    });
    assert_eq!(outcomes, [false, false]);
    assert_eq!(counts, Allocations::default());
    assert_eq!(control.rejected(), 2);
    assert_eq!(receiver.pending_info(1).unwrap(), before);
    let batch = receiver.begin_batch(1, 1).unwrap().unwrap();
    assert_prefixed_payload(&batch.records[0].payload, 1, &jsonl);
}

#[test]
fn complete_callback_invalid_ordinal_rejection_and_last_valid_ordinal_are_allocation_free() {
    let (record, jsonl) = prepared_record(AuditAction::AuthLogin);
    let (mut tap, control, mut receiver) = prepared_tap(4096, vec![], vec![]);
    let (outcomes, counts) = measure(|| {
        [
            tap.try_enqueue(&record, jsonl.as_bytes(), 0),
            tap.try_enqueue(&record, jsonl.as_bytes(), u64::MAX),
        ]
    });
    assert_eq!(outcomes, [false, true]);
    assert_eq!(counts, Allocations::default());
    assert_eq!(control.rejected(), 1);
    assert_eq!(receiver.pending_info(1).unwrap().records, 1);
    let batch = receiver.begin_batch(1, 1).unwrap().unwrap();
    assert_prefixed_payload(&batch.records[0].payload, u64::MAX, &jsonl);
}

#[test]
fn http_request_accounting_allocates_nothing() {
    use super::http_audit::{note_model, tests::offline_producer};
    use std::time::Duration;

    let dir = tempfile::TempDir::new().unwrap();
    let audit = offline_producer(&dir.path().join("audit/log.jsonl"));
    audit.install(
        [("POST", "/v1/inference")].into_iter(),
        ["known"].into_iter(),
    );
    let overlong = "x".repeat(4096);
    let ((), counts) = measure(|| {
        note_model("known"); // unarmed
        for model in ["known", "unknown", overlong.as_str()] {
            for (route, status) in [(Some(0), 200), (Some(0), 500), (Some(9), 400), (None, 404)] {
                audit.begin();
                note_model(model);
                audit.end(route, status, status != 500, Duration::from_micros(3));
            }
        }
    });
    assert_eq!(counts, Allocations::default());
    // The measured requests really were counted.
    audit.shutdown("signal", 0);
    let log = std::fs::read_to_string(dir.path().join("audit/log.jsonl")).unwrap();
    assert_eq!(log.matches("http_request_summary").count(), 6);
}

#[test]
fn disabled_http_audit_allocates_nothing() {
    let (result, counts) = measure(|| super::http_audit_for(None));
    assert!(result.unwrap().is_none());
    assert_eq!(counts, Allocations::default());
}
