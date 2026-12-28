// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Watches the Orin's temperature and acts on it (OpenSpec
//! `orin-thermal-fan-v1`, task group 4). What to do at which temperature is
//! decided in `smallaios_kernel::thermal`; this asks the sensor and carries
//! the decision out.
//!
//! [`poll`] runs in the idle loop and at every operator boundary, and asks
//! about once a second. [`watch`] runs in the timer interrupt, reads memory
//! only, and switches the board off if [`poll`] stays away or if work does
//! not stop when told to.

#![cfg(all(feature = "uefi", target_os = "uefi"))]

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use smallaios_kernel::tegra234::{bpmp::Client, ZONE_TJ_MAX};
use smallaios_kernel::thermal::{
    tenths, Action, Limits, Monitor, Overdue, Reading, Rotation, Watch,
};
use smallaios_kernel::work_gate::{self, Reason};

use crate::cooling::{self, counter, frequency, hardware};
use crate::uart;

struct Sensor {
    client: Client<hardware::Bpmp>,
    monitor: Monitor,
    /// When the sensor was last asked.
    asked: u64,
    /// What was last put on the console.
    announced: Option<Action>,
}

/// The sensor, for one user at a time. Not for interrupt handlers.
struct Slot {
    busy: AtomicBool,
    sensor: UnsafeCell<Option<Sensor>>,
}

// SAFETY: `with` hands out the contents to one caller at a time.
unsafe impl Sync for Slot {}

impl Slot {
    /// `None` if someone else is using it, or if monitoring has not begun.
    fn with<R>(&self, use_it: impl FnOnce(&mut Sensor) -> R) -> Option<R> {
        if self.busy.swap(true, Ordering::Acquire) {
            return None;
        }
        // SAFETY: `busy` was clear and is now set, so this is the only
        // reference until it is cleared below.
        let result = unsafe { &mut *self.sensor.get() }.as_mut().map(use_it);
        self.busy.store(false, Ordering::Release);
        result
    }
}

static SENSOR: Slot = Slot {
    busy: AtomicBool::new(false),
    sensor: UnsafeCell::new(None),
};
static WATCH: Watch = Watch::new();

/// Start watching. Work stays refused until a reading shows a cool board.
/// Call once the fan runs and the timer ticks.
pub fn begin() -> Result<(), &'static str> {
    let (channel, _) = hardware::open(false)?;
    let now = counter();
    let sensor = Sensor {
        client: Client::new(channel, cooling::bpmp_limit()),
        monitor: Monitor::new(Limits::ORIN, frequency(), now),
        asked: now.wrapping_sub(frequency()),
        announced: None,
    };
    if SENSOR.busy.swap(true, Ordering::Acquire) {
        return Err("the sensor is in use");
    }
    // SAFETY: as in `Slot::with`.
    unsafe { *SENSOR.sensor.get() = Some(sensor) };
    SENSOR.busy.store(false, Ordering::Release);
    work_gate::set_monitor(poll);
    Ok(())
}

/// Ask for the temperature if a second has passed, and do what follows from
/// it. Never from an interrupt handler.
pub fn poll() {
    let due = SENSOR.with(|sensor| {
        if counter().wrapping_sub(sensor.asked) < frequency() {
            return None;
        }
        let action = ask(sensor);
        WATCH.ran(action, counter());
        let news = sensor.announced.replace(action) != Some(action);
        Some((action, news, sensor.monitor.reading(counter())))
    });
    let Some((action, news, reading)) = due.flatten() else {
        return;
    };
    // First the gate, then the words: they say what the gate then does.
    match action {
        Action::Normal => work_gate::allow(),
        Action::RefuseNew(reason) => work_gate::refuse(reason),
        Action::StopWork(reason) => work_gate::stop(reason),
        Action::PowerOff(_) => work_gate::refuse(Reason::PoweringOff),
    }
    if news {
        announce(action, reading);
    }
    match action {
        Action::PowerOff(Reason::TooHot) => cooling::power_off("the chip is too hot"),
        Action::PowerOff(_) => cooling::power_off("the temperature was unknown for too long"),
        _ => {}
    }
}

fn ask(sensor: &mut Sensor) -> Action {
    sensor.asked = counter();
    let answer = sensor.client.temperature(ZONE_TJ_MAX);
    // Rotation is checked from task group 5 on.
    sensor
        .monitor
        .observe(answer, Rotation::NotChecked, counter())
}

fn announce(action: Action, reading: Reading) {
    uart::puts("[temp] ");
    show(reading);
    match action {
        // The gate stays closed after a power-off that did not happen.
        Action::Normal => match work_gate::refused() {
            None => uart::puts(". Work is accepted\n"),
            Some(reason) => {
                uart::puts(". Still no work, ");
                uart::puts(reason.name());
                uart::puts("\n");
            }
        },
        Action::RefuseNew(reason) => {
            uart::puts(". WARNING: no new work, ");
            uart::puts(reason.name());
            uart::puts("\n");
        }
        Action::StopWork(reason) => {
            uart::puts(". WARNING: all work stops, ");
            uart::puts(reason.name());
            uart::puts("\n");
        }
        Action::PowerOff(reason) => {
            uart::puts(". CRITICAL: ");
            uart::puts(reason.name());
            uart::puts("\n");
        }
    }
}

/// `40.2`, or `unknown:timeout`. Never an old number.
fn show(reading: Reading) {
    match reading {
        Reading::Known(value, _) => {
            let (negative, whole, tenth) = tenths(value);
            if negative {
                uart::puts("-");
            }
            uart::put_dec(whole as u64);
            uart::puts(".");
            uart::put_dec(tenth as u64);
        }
        Reading::Unknown(why) => {
            uart::puts("unknown:");
            uart::puts(why.name());
        }
    }
}

/// The heartbeat's fields, if this board is ours to cool.
pub fn heartbeat_fields() {
    let _ = SENSOR.with(|sensor| {
        uart::puts(" temp_c=");
        show(sensor.monitor.reading(counter()));
        uart::puts(" fan=full rotation=not-checked work=");
        uart::puts(match work_gate::refused() {
            None => "accepted",
            Some(reason) => reason.name(),
        });
    });
}

/// For a board that should be off and is not: look, say it, decide nothing.
/// Starts watching if nobody has. Call only while the fan runs, which proves
/// that the power controller can be asked.
pub fn look() {
    if SENSOR.with(|_| ()).is_none() {
        let _ = begin();
    }
    let _ = SENSOR.with(|sensor| {
        let action = ask(sensor);
        WATCH.ran(action, counter());
        uart::puts("[temp] ");
        show(sensor.monitor.reading(counter()));
        uart::puts("\n");
    });
}

/// Milliseconds since the monitor last ran, for the tests.
#[cfg(feature = "cooling-test")]
pub fn away_ms() -> u64 {
    WATCH.away_for(counter()) / (frequency() / 1000)
}

/// When the interrupt last tried to switch the board off, or 0.
static TRIED: AtomicU64 = AtomicU64::new(0);

/// From the timer interrupt, with interrupts masked. Asks nobody.
pub fn watch() {
    let now = counter();
    let Some(overdue) = WATCH.overdue(work_gate::is_working(), now, frequency()) else {
        return;
    };
    let tried = TRIED.load(Ordering::Relaxed);
    if tried != 0 && now.wrapping_sub(tried) < 10 * frequency() {
        return;
    }
    // On a line of its own: this may interrupt somebody's printing.
    uart::puts("\n");
    cooling::ask_for_power_off(match overdue {
        Overdue::Monitor => "nobody looked at the temperature for 30 s",
        Overdue::Work => "work did not stop within 10 s",
    });
    // Refused. Go back, so that whatever was interrupted may still reach a
    // boundary and end, and the monitor may run again.
    TRIED.store(counter() | 1, Ordering::Relaxed);
}

#[cfg(any(feature = "cooling-test", feature = "heat-board-test"))]
pub fn set_limits(limits: Limits) {
    let _ = SENSOR.with(|sensor| sensor.monitor.set_limits(limits));
}

/// The current temperature in thousandths of a degree.
#[cfg(any(feature = "cooling-test", feature = "heat-board-test"))]
pub fn temperature() -> Option<i32> {
    SENSOR.with(|sensor| match sensor.monitor.reading(counter()) {
        Reading::Known(value, _) => Some(value),
        Reading::Unknown(_) => None,
    })?
}
