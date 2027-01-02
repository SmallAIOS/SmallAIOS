// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Watches the Orin's temperature and acts on it (OpenSpec
//! `orin-thermal-fan-v1`, task group 4). What to do at which temperature is
//! decided in `smallaios_kernel::thermal`; this asks the sensor and carries
//! the decision out. Where the fan's speed signal can be read, a fan that
//! does not turn counts too (task group 5).
//!
//! [`poll`] runs in the idle loop and at every operator boundary, and asks
//! about once a second. [`watch`] runs in the timer interrupt, reads memory
//! only, and switches the board off if [`poll`] stays away or if work does
//! not stop when told to.

#![cfg(all(feature = "uefi", target_os = "uefi"))]

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[cfg(any(feature = "orin-gpu", feature = "pcie-probe"))]
use smallaios_kernel::tegra234::bpmp::{Error, Request};
use smallaios_kernel::tegra234::tach::{self, Speed, StartError};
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
    fan: Option<FanSpeed>,
}

/// The fan's speed signal, where it can be read.
struct FanSpeed {
    tach: hardware::Tach,
    speed: Speed,
}

impl Sensor {
    fn rotation(&self) -> Rotation {
        self.fan
            .as_ref()
            .map_or(Rotation::NotChecked, |fan| fan.speed.rotation())
    }

    /// Look if it is time. Returns the answer if it is a new one, and what it
    /// was before.
    fn look_at_fan(&mut self) -> Option<(Rotation, Rotation)> {
        let before = self.rotation();
        if let Some(fan) = &mut self.fan {
            if fan.speed.is_due(counter(), frequency()) {
                fan.speed.look(&mut fan.tach, counter(), frequency());
                // Only after a long operator, and only if the fan did not
                // seem to turn: up to two seconds to make sure.
                for _ in 0..tach::SETTLE_LOOKS {
                    if !fan.speed.is_unsure() {
                        break;
                    }
                    cooling::wait(frequency() / tach::SAMPLES_PER_SECOND);
                    fan.speed.look(&mut fan.tach, counter(), frequency());
                }
            }
        }
        let now = self.rotation();
        (now != before).then_some((before, now))
    }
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
        fan: None,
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

/// Try to read the fan's speed signal. Whatever goes wrong here, the fan goes
/// on at full speed. Call once, after the first [`poll`].
pub fn check_rotation() {
    let failed = SENSOR.with(|sensor| {
        let mut tach = match hardware::open_tach() {
            Ok(tach) => tach,
            Err(why) => return Some((why, None)),
        };
        match tach::start(&mut sensor.client, &mut tach) {
            Ok(clock_hz) => {
                sensor.fan = Some(FanSpeed {
                    tach,
                    speed: Speed::new(clock_hz, counter()),
                });
                None
            }
            Err(StartError::Bpmp(what, error)) => Some((what, Some(error.name()))),
            Err(StartError::Rate(_)) => Some(("its clock has a strange rate", None)),
            Err(StartError::ReadBack(_)) => Some(("its register does not answer", None)),
        }
    });
    match failed {
        Some(None) => uart::puts("[fan]  Rotation is checked from now on\n"),
        Some(Some((why, detail))) => {
            uart::puts("[fan]  Rotation not checked: ");
            uart::puts(why);
            if let Some(detail) = detail {
                uart::puts(": ");
                uart::puts(detail);
            }
            uart::puts("\n");
        }
        None => {}
    }
}

/// Ask for the temperature if a second has passed, and do what follows from
/// it. Never from an interrupt handler.
pub fn poll() {
    // The looks at the module's power, if a stage has begun them.
    #[cfg(feature = "orin-rates")]
    crate::rates::poll();
    let due = SENSOR.with(|sensor| {
        let fan_news = sensor.look_at_fan();
        if fan_news.is_none() && counter().wrapping_sub(sensor.asked) < frequency() {
            return None;
        }
        let action = ask(sensor);
        WATCH.ran(action, counter());
        let news = sensor.announced.replace(action) != Some(action);
        Some((action, news, sensor.monitor.reading(counter()), fan_news))
    });
    let Some((action, news, reading, fan_news)) = due.flatten() else {
        return;
    };
    // First the gate, then the words: they say what the gate then does.
    match action {
        Action::Normal => work_gate::allow(),
        Action::RefuseNew(reason) => work_gate::refuse(reason),
        Action::StopWork(reason) => work_gate::stop(reason),
        Action::PowerOff(_) => work_gate::refuse(Reason::PoweringOff),
    }
    // Said even if work was stopped already: it may be why the chip is hot.
    match fan_news {
        Some((_, Rotation::Stopped)) => uart::puts("[fan]  WARNING: the fan does not turn\n"),
        Some((Rotation::Stopped, _)) => uart::puts("[fan]  The fan turns again\n"),
        _ => {}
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
    let rotation = sensor.rotation();
    sensor.monitor.observe(answer, rotation, counter())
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

/// Temperature, rotation and turns per minute, if this board is ours to cool.
#[cfg(feature = "boot-screen")]
pub fn readings() -> Option<(Reading, Rotation, Option<u32>)> {
    SENSOR.with(|sensor| {
        (
            sensor.monitor.reading(counter()),
            sensor.rotation(),
            sensor.fan.as_ref().and_then(|fan| fan.speed.rpm()),
        )
    })
}

/// Ask the power controller something about the GPU, through the one client
/// there is. One request at a time: the caller lets [`poll`] run in between.
#[cfg(feature = "orin-gpu")]
pub fn ask_for_gpu(request: Request) -> Result<[u32; 2], Error> {
    SENSOR
        .with(|sensor| {
            if matches!(request, Request::SetPower(..)) {
                sensor.monitor.gpu_was_asked_for();
            }
            sensor.client.request_for_gpu(request)
        })
        // Nobody watches the temperature: then nobody may use the GPU.
        .unwrap_or(Err(Error::NotPermitted))
}

/// Ask the power controller one question of the reading stage, through the
/// one client there is. None of these questions changes anything.
#[cfg(feature = "orin-rates")]
pub fn read_rates(
    read: smallaios_kernel::tegra234::rates::Read,
) -> Result<smallaios_kernel::tegra234::rates::Reply, Error> {
    SENSOR
        .with(|sensor| sensor.client.read(read))
        .unwrap_or(Err(Error::NotPermitted))
}

/// The temperature as the sensor shows it now, for a look while a stage holds a
/// rate: [`millidegrees`] may be a second old and more. The monitor goes on
/// asking for itself, and judges nothing of this.
#[cfg(feature = "orin-rates")]
pub fn millidegrees_now() -> Option<i32> {
    SENSOR.with(|sensor| sensor.client.temperature(ZONE_TJ_MAX).ok())?
}

/// One of the few requests of a stage that change something, through the one
/// client there is.
#[cfg(feature = "orin-rates")]
pub fn change(
    change: smallaios_kernel::tegra234::raise::Change,
) -> Result<smallaios_kernel::tegra234::rates::Reply, Error> {
    SENSOR
        .with(|sensor| sensor.client.change(change))
        .unwrap_or(Err(Error::NotPermitted))
}

/// Ask for the clock or the reset of the power sensor's bus, and nothing else.
#[cfg(feature = "orin-rates")]
pub fn ask_for_power_sensor(request: Request) -> Result<[u32; 2], Error> {
    SENSOR
        .with(|sensor| sensor.client.request_for_power_sensor(request))
        .unwrap_or(Err(Error::NotPermitted))
}

/// Ask the power controller about the network chip's PCIe port. Questions
/// only: the client refuses everything else.
#[cfg(feature = "pcie-probe")]
pub fn ask_for_pcie(request: Request) -> Result<[u32; 2], Error> {
    SENSOR
        .with(|sensor| sensor.client.request_for_pcie(request))
        .unwrap_or(Err(Error::NotPermitted))
}

/// The heartbeat's fields, if this board is ours to cool.
pub fn heartbeat_fields() {
    let _ = SENSOR.with(|sensor| {
        uart::puts(" temp_c=");
        show(sensor.monitor.reading(counter()));
        uart::puts(" fan=full rotation=");
        uart::puts(match sensor.rotation() {
            Rotation::NotChecked => "not-checked",
            Rotation::Turning => "turning",
            Rotation::Stopped => "stopped",
        });
        if let Some(rpm) = sensor.fan.as_ref().and_then(|fan| fan.speed.rpm()) {
            uart::puts(" rpm=");
            uart::put_dec(rpm as u64);
        }
        uart::puts(" work=");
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
#[cfg(any(
    feature = "cooling-test",
    feature = "heat-board-test",
    feature = "soak-board-test",
    feature = "orin-rates",
    feature = "llm"
))]
pub fn millidegrees() -> Option<i32> {
    SENSOR.with(|sensor| match sensor.monitor.reading(counter()) {
        Reading::Known(value, _) => Some(value),
        Reading::Unknown(_) => None,
    })?
}
