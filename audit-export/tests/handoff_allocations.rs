// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Isolated integration binary: allocator instrumentation does not affect other
//! test binaries or production. Only this test thread's measured region counts.

use smallaios_audit_export::handoff::{channel, AppendOutcome, MAX_PAYLOAD_BYTES};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    static MEASURING: Cell<bool> = const { Cell::new(false) };
    static CALLS: Cell<(usize, usize, usize)> = const { Cell::new((0, 0, 0)) };
}

struct CountedSystem;

fn count(kind: usize) {
    let _ = MEASURING.try_with(|measuring| {
        if measuring.get() {
            let _ = CALLS.try_with(|calls| {
                let (alloc, realloc, dealloc) = calls.get();
                calls.set(match kind {
                    0 => (alloc + 1, realloc, dealloc),
                    1 => (alloc, realloc + 1, dealloc),
                    _ => (alloc, realloc, dealloc + 1),
                });
            });
        }
    });
}

// SAFETY: each operation delegates unchanged pointers/layouts to System. The
// instrumentation only touches non-allocating thread-local Cell counters.
unsafe impl GlobalAlloc for CountedSystem {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(0);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count(2);
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count(1);
        unsafe { System.realloc(ptr, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: CountedSystem = CountedSystem;

#[test]
fn producer_accept_overflow_reclaim_and_reject_do_not_allocate_or_free() {
    let (mut producer, mut receiver) = channel(64).unwrap();
    producer.try_append(0, b"acknowledged first");
    let batch = receiver.begin_batch(1, 1).unwrap().unwrap();
    receiver.acknowledge(batch.ticket).unwrap();
    let too_large = [0; MAX_PAYLOAD_BYTES + 1];
    CALLS.with(|calls| calls.set((0, 0, 0)));
    MEASURING.with(|flag| flag.set(true));
    let mut accepted = 0;
    for n in 1..=10_000 {
        if matches!(
            producer.try_append(n, &[5; 32]),
            AppendOutcome::Accepted { .. }
        ) {
            accepted += 1;
        }
    }
    let rejected = producer.try_append(10_001, &too_large);
    MEASURING.with(|flag| flag.set(false));
    assert_eq!(accepted, 10_000);
    assert_eq!(rejected, AppendOutcome::TooLarge);
    assert_eq!(
        CALLS.with(Cell::get),
        (0, 0, 0),
        "alloc/realloc/dealloc during producer calls"
    );
}
