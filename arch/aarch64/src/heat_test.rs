// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! TEST BUILDS ONLY. Work for the temperature monitor to refuse and stop.
//!
//! - `cooling-test` (QEMU): the device tree chooses the kind of work.
//! - `heat-board-test` (Orin): warm the chip a little with one core, watch
//!   it cool, then lower one limit after another to one degree below that,
//!   so that the board warns, stops work and switches itself off.
//!   Add `thermal-probe-bpmp` for a temperature from before the handover.
//! - `heat-silent-test` (Orin): pretend for 45 s that the sensor is gone.
//! - `soak-board-test` (Orin): half an hour idle, half an hour with one core
//!   busy.
//!
//! The board tests never aim for the real limits: they stop warming at
//! [`TOO_WARM`].

#![cfg(all(
    any(
        feature = "cooling-test",
        feature = "heat-board-test",
        feature = "heat-silent-test",
        feature = "soak-board-test"
    ),
    target_os = "uefi"
))]

use smallaios_kernel::work_gate::{self, Work};

use crate::cooling::{counter, frequency};
use crate::{tick, uart};

/// Keep one core busy for a twentieth of a second.
fn operator() {
    let start = counter();
    let mut x = [1.000_1_f64, 0.999_9, 1.000_2, 0.999_8];
    while counter().wrapping_sub(start) < frequency() / 20 {
        for _ in 0..2000 {
            for v in &mut x {
                *v = *v * 1.000_000_1 + 1e-9;
            }
        }
        core::hint::black_box(&mut x);
    }
}

/// What the idle loop does, for a kernel kept busy by a test.
fn housekeeping() {
    crate::heat::poll();
    tick::heartbeat_if_due();
}

/// Runs pieces of work, one after another, and says what becomes of them.
struct Worker {
    name: &'static str,
    work: Option<Work<'static>>,
    pieces: u64,
    done: u32,
    refused: bool,
}

impl Worker {
    const fn new(name: &'static str) -> Self {
        Self {
            name,
            work: None,
            pieces: 0,
            done: 0,
            refused: false,
        }
    }

    /// One operator, if there is work. `size` operators make one piece.
    fn step(&mut self, size: u32) {
        let Some(work) = &self.work else {
            match work_gate::begin() {
                Ok(work) => {
                    self.pieces += 1;
                    self.done = 0;
                    self.refused = false;
                    self.say("began", "");
                    self.work = Some(work);
                }
                Err(reason) if !self.refused => {
                    self.refused = true;
                    self.say("next one refused", reason.name());
                }
                Err(_) => {}
            }
            return;
        };
        if let Err(reason) = work.boundary() {
            self.say("stopped", reason.name());
            self.work = None;
            return;
        }
        operator();
        #[cfg(feature = "cooling-test")]
        if crate::cooling_test::has("slow-ops") {
            crate::cooling::wait(3 * frequency());
        }
        self.done += 1;
        if self.done == size {
            self.say("finished", "");
            self.work = None;
        }
    }

    fn say(&self, what: &str, why: &str) {
        uart::puts("[test] ");
        uart::puts(self.name);
        uart::puts(" ");
        uart::put_dec(self.pieces);
        uart::puts(" ");
        uart::puts(what);
        uart::puts(if why.is_empty() { "" } else { ": " });
        uart::puts(why);
        uart::puts("\n");
    }
}

#[cfg(feature = "cooling-test")]
pub fn run() {
    use crate::cooling_test::has;
    if has("stuck") {
        let _work = work_gate::begin();
        uart::puts("[test] an operator that never ends\n");
        loop {
            operator();
        }
    }
    if has("late") {
        {
            let _work = work_gate::begin();
            for _ in 0..640 {
                operator();
            }
        }
        uart::puts("[test] operator ended\n");
    }
    if has("deaf") {
        let work = work_gate::begin();
        uart::puts("[test] work that does not listen\n");
        loop {
            if let Ok(work) = &work {
                let _ = work.boundary();
            }
            operator();
            tick::heartbeat_if_due();
        }
    }
    if has("limits") {
        limits(1);
    }
    if has("soak") {
        soak(4);
    }
    let long = has("long-work");
    if long || has("work") {
        let mut worker = Worker::new("work");
        loop {
            worker.step(if long { u32::MAX } else { 120 });
            tick::heartbeat_if_due();
        }
    }
}

/// Warming ends here, whatever a test wants.
#[cfg(any(
    feature = "cooling-test",
    feature = "heat-board-test",
    feature = "soak-board-test"
))]
const TOO_WARM: i32 = 70_000;

/// Do `step` over and over for this many seconds.
fn for_seconds(seconds: u64, mut step: impl FnMut()) {
    let start = counter();
    while counter().wrapping_sub(start) < seconds * frequency() {
        step();
        housekeeping();
    }
}

#[cfg(any(
    feature = "cooling-test",
    feature = "heat-board-test",
    feature = "soak-board-test"
))]
fn say_temperature(what: &str, value: i32) {
    uart::puts("[test] ");
    uart::puts(what);
    uart::puts(" ");
    uart::put_dec(value.unsigned_abs() as u64);
    uart::puts(" thousandths of a degree\n");
}

/// The mean of ten seconds.
#[cfg(any(feature = "cooling-test", feature = "heat-board-test"))]
fn average(mut step: impl FnMut()) -> Option<i32> {
    let (mut sum, mut count) = (0i64, 0i64);
    for _ in 0..10 {
        for_seconds(1, &mut step);
        if let Some(t) = crate::heat::millidegrees() {
            sum += t as i64;
            count += 1;
        }
    }
    (count > 0).then(|| (sum / count) as i32)
}

/// Sleep until the next tick.
#[cfg(any(
    feature = "cooling-test",
    feature = "heat-board-test",
    feature = "soak-board-test"
))]
fn nap() {
    // SAFETY: waits for an interrupt; the timer sends one every millisecond.
    unsafe { core::arch::asm!("wfi", options(nomem, nostack, preserves_flags)) };
}

/// As much heat as one core can make in a twentieth of a second: both
/// vector units and both load units, with nothing waiting for anything.
/// Nothing while the chip is [`TOO_WARM`] or its temperature unknown.
#[cfg(any(
    feature = "cooling-test",
    feature = "heat-board-test",
    feature = "soak-board-test"
))]
fn warm() {
    if crate::heat::millidegrees().is_none_or(|t| t >= TOO_WARM) {
        nap();
        return;
    }
    let data = [0u64; 16];
    let start = counter();
    while counter().wrapping_sub(start) < frequency() / 20 {
        // SAFETY: reads `data`, and changes only the registers named.
        unsafe {
            core::arch::asm!(
                "2:",
                "ldp q16, q17, [{data}]",
                "fmla v0.4s, v16.4s, v17.4s",
                "fmla v1.4s, v16.4s, v17.4s",
                "fmla v2.4s, v16.4s, v17.4s",
                "fmla v3.4s, v16.4s, v17.4s",
                "ldp q18, q19, [{data}, #64]",
                "fmla v4.4s, v18.4s, v19.4s",
                "fmla v5.4s, v18.4s, v19.4s",
                "fmla v6.4s, v18.4s, v19.4s",
                "fmla v7.4s, v18.4s, v19.4s",
                "subs {n}, {n}, #1",
                "b.ne 2b",
                data = in(reg) data.as_ptr(),
                n = inout(reg) 10_000u64 => _,
                out("v0") _, out("v1") _, out("v2") _, out("v3") _,
                out("v4") _, out("v5") _, out("v6") _, out("v7") _,
                out("v16") _, out("v17") _, out("v18") _, out("v19") _,
                options(nostack, readonly),
            );
        }
    }
}

#[cfg(feature = "heat-board-test")]
pub fn run() {
    limits(60);
}

/// Idle, busy and idle again for `seconds` each, then one limit after the
/// other. Ends with the board switched off.
#[cfg(any(feature = "cooling-test", feature = "heat-board-test"))]
fn limits(seconds: u64) {
    use smallaios_kernel::thermal::Limits;
    uart::puts("[test] BOARD TEST BUILD: heat. Phase 1, idle\n");
    for_seconds(seconds, nap);
    let Some(idle) = average(nap) else {
        uart::puts("[test] FAIL: no temperature\n");
        return;
    };
    say_temperature("idle", idle);
    uart::puts("[test] Phase 2, one core busy\n");
    for_seconds(seconds, warm);
    let busy = average(warm).unwrap_or(idle);
    say_temperature("busy", busy);
    uart::puts("[test] Phase 3, idle\n");
    for_seconds(seconds, nap);
    let after = average(nap).unwrap_or(idle);
    say_temperature("idle again", after);
    if after > 60_000 {
        uart::puts("[test] FAIL: too warm to test the limits\n");
        return;
    }
    // One core hardly warms this chip when the fan runs, so the limits come
    // down to the temperature and not the other way round: each in turn to
    // one degree below idle. The board then acts on real readings without
    // being heated, and each step can be seen on its own.
    let trigger = after - 1000;
    say_temperature("TEST LIMIT for each step in turn:", trigger);
    uart::puts("[test] Phase 4, until the board switches itself off\n");
    let mut long = Worker::new("long work");
    let mut short = Worker::new("short work");
    let mut step = || {
        long.step(u32::MAX);
        short.step(20);
    };
    for_seconds(5, &mut step);
    let mut limits = Limits {
        resume: trigger - 1000,
        refuse: trigger,
        ..Limits::ORIN
    };
    uart::puts("[test] Lowered: no new work\n");
    crate::heat::set_limits(limits);
    let mut reached = until(|| work_gate::refused().is_some(), &mut step);
    for_seconds(5, &mut step);
    limits.stop = trigger;
    uart::puts("[test] Lowered: all work stops\n");
    crate::heat::set_limits(limits);
    reached &= until(|| work_gate::stopping().is_some(), &mut step);
    for_seconds(5, &mut step);
    limits.off = trigger;
    uart::puts("[test] Lowered: switch off\n");
    crate::heat::set_limits(limits);
    until(|| false, &mut step);
    crate::heat::set_limits(Limits::ORIN);
    uart::puts(if reached {
        "[test] FAIL: the board is still on\n"
    } else {
        "[test] FAIL: a limit was not reached\n"
    });
}

/// Do `step` until `done`, for a minute at most. Returns whether it was.
#[cfg(any(feature = "cooling-test", feature = "heat-board-test"))]
fn until(done: impl Fn() -> bool, mut step: impl FnMut()) -> bool {
    for _ in 0..60 {
        if done() {
            return true;
        }
        for_seconds(1, &mut step);
    }
    done()
}

#[cfg(feature = "heat-silent-test")]
pub fn run() {
    use crate::cooling::hardware::SILENT;
    use core::sync::atomic::Ordering::Relaxed;
    uart::puts("[test] BOARD TEST BUILD: silent sensor. Normal for 10 s\n");
    let mut long = Worker::new("long work");
    let mut short = Worker::new("short work");
    let mut step = || {
        long.step(u32::MAX);
        short.step(20);
        crate::cooling::wait(frequency() / 20);
    };
    for_seconds(10, &mut step);
    uart::puts("[test] The sensor is silent from now on, for 45 s\n");
    SILENT.store(true, Relaxed);
    for_seconds(45, &mut step);
    uart::puts("[test] The sensor answers again\n");
    SILENT.store(false, Relaxed);
    for_seconds(10, &mut step);
    uart::puts("[test] DONE\n");
}

#[cfg(feature = "soak-board-test")]
pub fn run() {
    soak(30 * 60);
}

/// Idle and busy for `seconds` each. The normal limits stay in force, and
/// [`warm`] stops well below them. The heartbeats tell the rest.
#[cfg(any(feature = "cooling-test", feature = "soak-board-test"))]
fn soak(seconds: u64) {
    use core::cell::Cell;
    let (highest, unknown, refused) = (Cell::new(i32::MIN), Cell::new(false), Cell::new(false));
    let look = || {
        match crate::heat::millidegrees() {
            Some(t) => highest.set(highest.get().max(t)),
            None => unknown.set(true),
        }
        refused.set(refused.get() || work_gate::refused().is_some());
    };
    uart::puts("[test] BOARD TEST BUILD: soak. Phase 1, idle\n");
    for_seconds(seconds, || {
        nap();
        look();
    });
    say_temperature("highest while idle", highest.replace(i32::MIN));
    uart::puts("[test] Phase 2, one core busy\n");
    let mut worker = Worker::new("load");
    for_seconds(seconds, || {
        worker.step(1200);
        warm();
        look();
    });
    say_temperature("highest while busy", highest.get());
    uart::puts(if unknown.get() {
        "[test] FAIL: a reading was missing\n"
    } else if refused.get() {
        "[test] FAIL: work was refused\n"
    } else if highest.get() >= TOO_WARM {
        "[test] FAIL: the load was held back at 70 degrees\n"
    } else {
        "[test] PASS: soak\n"
    });
}
