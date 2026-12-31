// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! What to do at which temperature (OpenSpec `orin-thermal-fan-v1`,
//! design decisions 6 and 7).
//!
//! No hardware here: readings and the time go in, an [`Action`] comes out.
//! All times are counts of a free-running 64-bit counter and are only ever
//! compared by difference, so the counter may wrap.

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};

use crate::tegra234::bpmp;
use crate::work_gate::Reason;

/// Readings outside this range, in thousandths of a degree, are nonsense.
pub const PLAUSIBLE: core::ops::RangeInclusive<i32> = -40_000..=125_000;

/// A reading older than this many seconds is not current.
const STALE_SECONDS: u64 = 3;
/// Seconds without a known reading until new work is refused.
const REFUSE_UNKNOWN_SECONDS: u64 = 3;
/// Seconds without a known reading until work stops, or the board goes off.
const STOP_UNKNOWN_SECONDS: u64 = 30;
/// Critical readings, with no lower one between them, until power-off.
const CRITICAL_READINGS: u32 = 3;
/// Seconds work has to end after it was told to.
const WORK_STOP_SECONDS: u64 = 10;
/// Seconds the monitor may be away.
pub const MONITOR_SECONDS: u64 = 30;

/// Temperatures in thousandths of a degree Celsius.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Work is accepted again below this.
    pub resume: i32,
    /// No new work from here on.
    pub refuse: i32,
    /// Running work ends from here on.
    pub stop: i32,
    /// The board switches off from here on.
    pub off: i32,
}

impl Limits {
    /// Below the firmware's own limits, which end at 105 °C.
    pub const ORIN: Self = Self {
        resume: 80_000,
        refuse: 85_000,
        stop: 95_000,
        off: 100_000,
    };
}

/// Why there is no temperature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unknown {
    /// Nobody has asked yet.
    NoReadingYet,
    /// The last one is too old.
    TooOld,
    /// The power controller did not give one.
    Bpmp(bpmp::Error),
    /// It gave an impossible one.
    Implausible,
    /// Somebody else measures it, and has not said.
    NotSupplied,
}

impl Unknown {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::NoReadingYet => "no-reading-yet",
            Self::TooOld => "too-old",
            Self::Bpmp(error) => error.name(),
            Self::Implausible => "implausible",
            Self::NotSupplied => "not-supplied",
        }
    }
}

/// A temperature, or the reason there is none. Never a stale or invented
/// number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reading {
    /// Thousandths of a degree Celsius, and when it was read.
    Known(i32, u64),
    Unknown(Unknown),
}

impl Reading {
    pub fn new(answer: Result<i32, bpmp::Error>, now: u64) -> Self {
        match answer {
            Ok(value) if PLAUSIBLE.contains(&value) => Self::Known(value, now),
            Ok(_) => Self::Unknown(Unknown::Implausible),
            Err(error) => Self::Unknown(Unknown::Bpmp(error)),
        }
    }

    /// The same reading, looked at later.
    pub fn at(self, now: u64, second: u64) -> Self {
        match self {
            Self::Known(_, read) if now.wrapping_sub(read) > STALE_SECONDS * second => {
                Self::Unknown(Unknown::TooOld)
            }
            other => other,
        }
    }
}

/// What is known about the fan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rotation {
    NotChecked,
    Turning,
    /// Known not to turn.
    Stopped,
}

/// What to do, mildest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Normal,
    RefuseNew(Reason),
    StopWork(Reason),
    PowerOff(Reason),
}

impl Action {
    const fn severity(&self) -> u8 {
        match self {
            Self::Normal => 0,
            Self::RefuseNew(_) => 1,
            Self::StopWork(_) => 2,
            Self::PowerOff(_) => 3,
        }
    }
}

/// Everything the decision depends on.
#[derive(Debug, Clone, Copy)]
pub struct Facts {
    /// The temperature, if this attempt gave one.
    pub now: Option<i32>,
    /// The last known temperature, if there ever was one.
    pub last_known: Option<i32>,
    /// Counts since it was read, or since monitoring began.
    pub unknown_for: u64,
    /// Critical readings with no lower one between them.
    pub critical: u32,
    pub rotation: Rotation,
}

/// The table in design decision 6, without the memory [`Monitor`] adds.
pub fn decide(facts: &Facts, limits: &Limits, second: u64) -> Action {
    use Action::*;
    let fan_stopped = facts.rotation == Rotation::Stopped;
    let hot = match facts.now {
        Some(t) if t >= limits.off && facts.critical >= CRITICAL_READINGS => {
            PowerOff(Reason::TooHot)
        }
        Some(t) if t >= limits.stop => StopWork(Reason::TooHot),
        Some(t) if t >= limits.refuse => RefuseNew(Reason::TooHot),
        Some(_) => Normal,
        None if facts.unknown_for >= STOP_UNKNOWN_SECONDS * second => {
            let was_cool = facts.last_known.is_some_and(|t| t < limits.stop);
            if was_cool && !fan_stopped {
                StopWork(Reason::TemperatureUnknown)
            } else {
                PowerOff(Reason::TemperatureUnknown)
            }
        }
        None if facts.unknown_for >= REFUSE_UNKNOWN_SECONDS * second => {
            RefuseNew(Reason::TemperatureUnknown)
        }
        None => Normal,
    };
    if fan_stopped && hot.severity() < 2 {
        StopWork(Reason::FanStopped)
    } else {
        hot
    }
}

/// Remembers what [`decide`] needs, and holds a decision until the board is
/// known to be cool again.
pub struct Monitor {
    limits: Limits,
    /// Counts per second.
    second: u64,
    reading: Reading,
    last_known: Option<i32>,
    /// When `last_known` was read, or when monitoring began.
    known_at: u64,
    critical: u32,
    action: Action,
    /// The GPU may have power: see [`Monitor::gpu_was_asked_for`].
    #[cfg(feature = "orin-gpu")]
    gpu: bool,
}

impl Monitor {
    /// No work is accepted until the first reading shows a cool board.
    pub const fn new(limits: Limits, second: u64, now: u64) -> Self {
        Self {
            limits,
            second,
            reading: Reading::Unknown(Unknown::NoReadingYet),
            last_known: None,
            known_at: now,
            critical: 0,
            action: Action::RefuseNew(Reason::TemperatureUnknown),
            #[cfg(feature = "orin-gpu")]
            gpu: false,
        }
    }

    /// Somebody asked for the GPU's power, whatever the answer. Nothing here
    /// switches it off again, so from now on a temperature that stays unknown
    /// switches the board off, also if it was cool before.
    #[cfg(feature = "orin-gpu")]
    pub fn gpu_was_asked_for(&mut self) {
        self.gpu = true;
    }

    /// Take one answer from the sensor and say what to do.
    pub fn observe(
        &mut self,
        answer: Result<i32, bpmp::Error>,
        rotation: Rotation,
        now: u64,
    ) -> Action {
        self.reading = Reading::new(answer, now);
        let known = match self.reading {
            Reading::Known(value, _) => Some(value),
            Reading::Unknown(_) => None,
        };
        if let Some(value) = known {
            self.last_known = Some(value);
            self.known_at = now;
            self.critical = if value >= self.limits.off {
                self.critical.saturating_add(1)
            } else {
                0
            };
        }
        let fresh = decide(
            &Facts {
                now: known,
                last_known: self.last_known,
                unknown_for: now.wrapping_sub(self.known_at),
                critical: self.critical,
                rotation,
            },
            &self.limits,
            self.second,
        );
        #[cfg(feature = "orin-gpu")]
        let fresh = match fresh {
            Action::StopWork(reason @ Reason::TemperatureUnknown) if self.gpu => {
                Action::PowerOff(reason)
            }
            other => other,
        };
        let cool = known.is_some_and(|t| t < self.limits.resume) && rotation != Rotation::Stopped;
        let final_word = matches!(self.action, Action::PowerOff(_));
        if (cool && !final_word) || fresh.severity() >= self.action.severity() {
            self.action = fresh;
        } else {
            // Held, but perhaps no longer for the reason it began with. What
            // keeps work away now is that no reading is low enough.
            let over = |reason| match reason {
                Reason::TemperatureUnknown => known.is_some(),
                Reason::FanStopped => rotation != Rotation::Stopped,
                _ => false,
            };
            let now = match known {
                Some(_) => Reason::TooHot,
                None => Reason::TemperatureUnknown,
            };
            self.action = match self.action {
                Action::RefuseNew(reason) if over(reason) => Action::RefuseNew(now),
                Action::StopWork(reason) if over(reason) => Action::StopWork(now),
                other => other,
            };
        }
        self.action
    }

    pub fn action(&self) -> Action {
        self.action
    }

    /// What to show for the temperature at this moment.
    pub fn reading(&self, now: u64) -> Reading {
        self.reading.at(now, self.second)
    }

    pub fn set_limits(&mut self, limits: Limits) {
        self.limits = limits;
    }
}

/// What the timer interrupt found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overdue {
    /// The monitor did not run for 30 seconds.
    Monitor,
    /// Work went on 10 seconds after it was told to stop.
    Work,
}

/// Lets the timer interrupt notice that the monitor or a stop did not get
/// through. Memory only, safe to read from an interrupt handler.
pub struct Watch {
    armed: AtomicBool,
    last_run: AtomicU64,
    stopping: AtomicBool,
    stop_since: AtomicU64,
}

impl Watch {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Self {
            armed: AtomicBool::new(false),
            last_run: AtomicU64::new(0),
            stopping: AtomicBool::new(false),
            stop_since: AtomicU64::new(0),
        }
    }

    /// The monitor ran and decided this. The first call arms the watch.
    pub fn ran(&self, action: Action, now: u64) {
        self.last_run.store(now, SeqCst);
        let stop = action.severity() >= 2;
        if stop && !self.stopping.load(SeqCst) {
            // The time first: an interrupt may come between the two.
            self.stop_since.store(now, SeqCst);
        }
        self.stopping.store(stop, SeqCst);
        self.armed.store(true, SeqCst);
    }

    /// Counts since the monitor last ran.
    pub fn away_for(&self, now: u64) -> u64 {
        now.wrapping_sub(self.last_run.load(SeqCst))
    }

    /// From the interrupt. `working` says whether any work is in progress.
    pub fn overdue(&self, working: bool, now: u64, second: u64) -> Option<Overdue> {
        if !self.armed.load(SeqCst) {
            return None;
        }
        if self.away_for(now) >= MONITOR_SECONDS * second {
            Some(Overdue::Monitor)
        } else if working
            && self.stopping.load(SeqCst)
            && now.wrapping_sub(self.stop_since.load(SeqCst)) >= WORK_STOP_SECONDS * second
        {
            Some(Overdue::Work)
        } else {
            None
        }
    }
}

/// A temperature for people: sign, whole degrees, tenths. Cut off and not
/// rounded, so 84.96 does not look like 85.0.
pub const fn tenths(millidegrees: i32) -> (bool, u32, u32) {
    let size = millidegrees.unsigned_abs();
    (
        millidegrees < 0 && size >= 100,
        size / 1000,
        size % 1000 / 100,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tegra234::bpmp::Error::Timeout;
    use alloc::{vec, vec::Vec};
    use Action::*;
    use Reason::{FanStopped, TemperatureUnknown, TooHot};
    use Rotation::{NotChecked, Stopped, Turning};

    const S: u64 = 1000;
    const L: Limits = Limits::ORIN;

    #[test]
    fn a_reading_is_known_only_in_range() {
        for good in [-40_000, 0, 125_000] {
            assert_eq!(Reading::new(Ok(good), 7), Reading::Known(good, 7));
        }
        for bad in [-40_001, 125_001, 200_000, i32::MIN, i32::MAX] {
            assert_eq!(
                Reading::new(Ok(bad), 7),
                Reading::Unknown(Unknown::Implausible)
            );
        }
        assert_eq!(
            Reading::new(Err(Timeout), 7),
            Reading::Unknown(Unknown::Bpmp(Timeout))
        );
    }

    #[test]
    fn a_reading_grows_too_old_also_across_the_wrap() {
        for read in [0, 5, u64::MAX, u64::MAX - 2 * S, u64::MAX - 3 * S] {
            let reading = Reading::Known(50_000, read);
            for (age, current) in [(0, true), (3 * S, true), (3 * S + 1, false)] {
                let seen = reading.at(read.wrapping_add(age), S);
                let expected = if current {
                    reading
                } else {
                    Reading::Unknown(Unknown::TooOld)
                };
                assert_eq!(seen, expected, "read at {read}, {age} later");
            }
        }
        // Why it was unknown does not change with time.
        let unknown = Reading::Unknown(Unknown::Implausible);
        assert_eq!(unknown.at(1 << 60, S), unknown);
    }

    fn known(t: i32, critical: u32, rotation: Rotation) -> Action {
        let facts = Facts {
            now: Some(t),
            last_known: Some(t),
            unknown_for: 0,
            critical,
            rotation,
        };
        decide(&facts, &L, S)
    }

    fn unknown(last_known: Option<i32>, unknown_for: u64, rotation: Rotation) -> Action {
        let facts = Facts {
            now: None,
            last_known,
            unknown_for,
            critical: 0,
            rotation,
        };
        decide(&facts, &L, S)
    }

    #[test]
    fn table_known_temperature() {
        for rotation in [NotChecked, Turning] {
            for (t, critical, expected) in [
                (-40_000, 0, Normal),
                (84_999, 0, Normal),
                (85_000, 0, RefuseNew(TooHot)),
                (85_001, 0, RefuseNew(TooHot)),
                (94_999, 0, RefuseNew(TooHot)),
                (95_000, 0, StopWork(TooHot)),
                (95_001, 0, StopWork(TooHot)),
                (99_999, 0, StopWork(TooHot)),
                (100_000, 1, StopWork(TooHot)),
                (100_000, 2, StopWork(TooHot)),
                (100_000, 3, PowerOff(TooHot)),
                (100_001, 3, PowerOff(TooHot)),
                (125_000, 4, PowerOff(TooHot)),
            ] {
                assert_eq!(known(t, critical, rotation), expected, "{t} x{critical}");
            }
        }
    }

    #[test]
    fn table_known_temperature_without_a_turning_fan() {
        for (t, critical, expected) in [
            (20_000, 0, StopWork(FanStopped)),
            (84_999, 0, StopWork(FanStopped)),
            (85_000, 0, StopWork(FanStopped)),
            (95_000, 0, StopWork(TooHot)),
            (100_000, 2, StopWork(TooHot)),
            (100_000, 3, PowerOff(TooHot)),
        ] {
            assert_eq!(known(t, critical, Stopped), expected, "{t} x{critical}");
        }
    }

    #[test]
    fn table_unknown_temperature() {
        let cool = Some(94_999);
        let hot = Some(95_000);
        for rotation in [NotChecked, Turning] {
            for last in [cool, hot, None] {
                assert_eq!(unknown(last, 3 * S - 1, rotation), Normal);
                for age in [3 * S, 3 * S + 1, 30 * S - 1] {
                    assert_eq!(unknown(last, age, rotation), RefuseNew(TemperatureUnknown));
                }
            }
            for age in [30 * S, 30 * S + 1, 1000 * S] {
                assert_eq!(unknown(cool, age, rotation), StopWork(TemperatureUnknown));
                assert_eq!(unknown(hot, age, rotation), PowerOff(TemperatureUnknown));
                assert_eq!(unknown(None, age, rotation), PowerOff(TemperatureUnknown));
            }
        }
        for last in [cool, hot, None] {
            for age in [0, 3 * S - 1, 3 * S, 30 * S - 1] {
                assert_eq!(unknown(last, age, Stopped), StopWork(FanStopped));
            }
            assert_eq!(unknown(last, 30 * S, Stopped), PowerOff(TemperatureUnknown));
        }
    }

    /// Feeds one answer a second and returns the actions.
    fn run(start: u64, answers: &[Option<i32>]) -> Vec<Action> {
        let mut monitor = Monitor::new(L, S, start);
        answers
            .iter()
            .enumerate()
            .map(|(i, answer)| {
                let now = start.wrapping_add(i as u64 * S);
                monitor.observe(answer.ok_or(Timeout), NotChecked, now)
            })
            .collect()
    }

    #[test]
    fn no_work_before_the_first_cool_reading() {
        let monitor = Monitor::new(L, S, 0);
        assert_eq!(monitor.action(), RefuseNew(TemperatureUnknown));
        assert_eq!(monitor.reading(0), Reading::Unknown(Unknown::NoReadingYet));
        assert_eq!(
            run(0, &[None, Some(82_000), Some(79_999)]),
            [RefuseNew(TemperatureUnknown), RefuseNew(TooHot), Normal]
        );
    }

    #[test]
    fn a_held_decision_gives_the_reason_that_still_applies() {
        let mut answers = vec![Some(50_000)];
        answers.resize(31, None);
        answers.extend([Some(88_000), None, Some(82_000), Some(79_000)]);
        assert_eq!(
            run(0, &answers)[30..],
            [
                StopWork(TemperatureUnknown),
                StopWork(TooHot),
                StopWork(TooHot),
                StopWork(TooHot),
                Normal
            ]
        );
        // At the same severity the newest reason counts.
        let mut monitor = Monitor::new(L, S, 0);
        monitor.observe(Ok(96_000), Turning, 0);
        let action = monitor.observe(Ok(50_000), Stopped, S);
        assert_eq!(action, StopWork(FanStopped));
        let action = monitor.observe(Ok(96_000), Stopped, 2 * S);
        assert_eq!(action, StopWork(TooHot));
    }

    #[test]
    fn changed_limits_apply_from_the_next_reading() {
        let mut monitor = Monitor::new(L, S, 0);
        assert_eq!(monitor.observe(Ok(45_000), NotChecked, 0), Normal);
        monitor.set_limits(Limits {
            resume: 40_000,
            refuse: 45_000,
            stop: 46_000,
            off: 47_000,
        });
        let actions =
            [45_000, 46_000, 47_000, 47_000, 47_000].map(|t| monitor.observe(Ok(t), NotChecked, S));
        assert_eq!(
            actions,
            [
                RefuseNew(TooHot),
                StopWork(TooHot),
                StopWork(TooHot),
                StopWork(TooHot),
                PowerOff(TooHot)
            ]
        );
    }

    #[test]
    fn three_critical_readings_switch_off() {
        let c = Some(100_000);
        assert_eq!(
            run(0, &[c, c, c])[1..],
            [StopWork(TooHot), PowerOff(TooHot)]
        );
        // A failed reading neither counts nor resets.
        assert_eq!(
            run(0, &[c, None, c, None, c])[2..],
            [StopWork(TooHot), StopWork(TooHot), PowerOff(TooHot)]
        );
        // Nor does an impossible one.
        assert_eq!(run(0, &[c, c, Some(200_000)])[2], StopWork(TooHot));
        assert_eq!(run(0, &[c, c, Some(200_000), c])[3], PowerOff(TooHot));
    }

    #[test]
    fn a_lower_reading_starts_the_count_again() {
        let c = Some(100_000);
        for lower in [99_999, 90_000, 20_000] {
            let actions = run(0, &[c, c, Some(lower), c, c, Some(lower), c, c, c]);
            assert!(!actions[..8].iter().any(|a| matches!(a, PowerOff(_))));
            assert_eq!(actions[8], PowerOff(TooHot));
        }
    }

    #[test]
    fn work_resumes_only_below_eighty() {
        let actions = run(
            0,
            &[
                Some(50_000),
                Some(95_000),
                Some(82_000),
                Some(80_000),
                None,
                Some(79_999),
                Some(84_999),
                Some(85_000),
                Some(80_000),
                Some(79_900),
            ],
        );
        assert_eq!(
            actions,
            [
                Normal,
                StopWork(TooHot),
                StopWork(TooHot),
                StopWork(TooHot),
                StopWork(TooHot),
                Normal,
                Normal,
                RefuseNew(TooHot),
                RefuseNew(TooHot),
                Normal,
            ]
        );
    }

    #[test]
    fn a_stopped_fan_keeps_work_away_even_when_cool() {
        let mut monitor = Monitor::new(L, S, 0);
        assert_eq!(monitor.observe(Ok(40_000), Turning, 0), Normal);
        assert_eq!(
            monitor.observe(Ok(40_000), Stopped, S),
            StopWork(FanStopped)
        );
        assert_eq!(
            monitor.observe(Err(Timeout), Stopped, 2 * S),
            StopWork(FanStopped)
        );
        // It turns again. Work waits for a reason that still holds.
        assert_eq!(
            monitor.observe(Err(Timeout), Turning, 3 * S),
            StopWork(TemperatureUnknown)
        );
        assert_eq!(
            monitor.observe(Ok(82_000), Turning, 4 * S),
            StopWork(TooHot)
        );
        assert_eq!(monitor.observe(Ok(40_000), Turning, 5 * S), Normal);
    }

    #[test]
    fn losing_the_sensor_also_across_the_wrap() {
        for start in [0, u64::MAX - S, u64::MAX - 10 * S] {
            let mut cool = vec![Some(50_000)];
            cool.resize(41, None);
            let actions = run(start, &cool);
            assert!(actions[..3].iter().all(|a| *a == Normal));
            assert!(actions[3..30]
                .iter()
                .all(|a| *a == RefuseNew(TemperatureUnknown)));
            assert!(actions[30..]
                .iter()
                .all(|a| *a == StopWork(TemperatureUnknown)));

            let mut hot = vec![Some(50_000), Some(95_000)];
            hot.resize(40, None);
            let actions = run(start, &hot);
            assert!(actions[1..31].iter().all(|a| *a == StopWork(TooHot)));
            assert_eq!(actions[31], PowerOff(TemperatureUnknown));

            let actions = run(start, &[None; 31]);
            assert!(actions[..30]
                .iter()
                .all(|a| *a == RefuseNew(TemperatureUnknown)));
            assert_eq!(actions[30], PowerOff(TemperatureUnknown));
        }
    }

    #[cfg(feature = "orin-gpu")]
    #[test]
    fn losing_the_sensor_with_the_gpu_on_switches_off() {
        for start in [0, u64::MAX - 10 * S] {
            for rotation in [NotChecked, Turning] {
                let mut monitor = Monitor::new(L, S, start);
                let mut look = |answer, t: u64, gpu| {
                    if gpu {
                        monitor.gpu_was_asked_for();
                    }
                    monitor.observe(answer, rotation, start.wrapping_add(t))
                };
                assert_eq!(look(Ok(40_000), 0, false), Normal);
                // Asked for while the sensor is lost already: the time counts
                // from the last reading.
                assert_eq!(look(Err(Timeout), 2 * S, true), Normal);
                for t in [3 * S, 30 * S - 1] {
                    let action = look(Err(Timeout), t, false);
                    assert_eq!(action, RefuseNew(TemperatureUnknown));
                }
                let action = look(Err(Timeout), 30 * S, false);
                assert_eq!(action, PowerOff(TemperatureUnknown));
            }
        }
        // With a temperature nothing is different.
        let mut monitor = Monitor::new(L, S, 0);
        monitor.gpu_was_asked_for();
        for (t, expected) in [
            (40_000, Normal),
            (85_000, RefuseNew(TooHot)),
            (95_000, StopWork(TooHot)),
        ] {
            assert_eq!(monitor.observe(Ok(t), Turning, 100 * S), expected);
        }
    }

    #[test]
    fn power_off_is_final() {
        let c = Some(100_000);
        let actions = run(0, &[c, c, c, Some(20_000), None]);
        assert!(actions[2..].iter().all(|a| *a == PowerOff(TooHot)));
    }

    #[test]
    fn the_reading_shown_is_never_stale() {
        let mut monitor = Monitor::new(L, S, 0);
        monitor.observe(Ok(41_000), NotChecked, 5);
        assert_eq!(monitor.reading(3 * S + 5), Reading::Known(41_000, 5));
        assert_eq!(
            monitor.reading(3 * S + 6),
            Reading::Unknown(Unknown::TooOld)
        );
        // One failure is enough to stop showing the old value.
        monitor.observe(Err(Timeout), NotChecked, 6);
        assert_eq!(monitor.reading(6), Reading::Unknown(Unknown::Bpmp(Timeout)));
    }

    #[test]
    fn the_watch_notices_a_monitor_that_stays_away() {
        for start in [0, u64::MAX - S] {
            let watch = Watch::new();
            let at = |t: u64| start.wrapping_add(t);
            assert_eq!(watch.overdue(true, at(1000 * S), S), None, "not armed");
            watch.ran(Normal, at(0));
            for working in [false, true] {
                assert_eq!(watch.overdue(working, at(30 * S - 1), S), None);
                assert_eq!(
                    watch.overdue(working, at(30 * S), S),
                    Some(Overdue::Monitor)
                );
            }
            watch.ran(Normal, at(30 * S));
            assert_eq!(watch.overdue(true, at(30 * S), S), None);
        }
    }

    #[test]
    fn the_watch_notices_work_that_does_not_stop() {
        for start in [0, u64::MAX - S] {
            let watch = Watch::new();
            let at = |t: u64| start.wrapping_add(t);
            watch.ran(RefuseNew(TooHot), at(0));
            watch.ran(StopWork(TooHot), at(5 * S));
            // The monitor keeps running; the time to stop does not restart.
            watch.ran(StopWork(TemperatureUnknown), at(14 * S));
            assert_eq!(watch.overdue(true, at(15 * S - 1), S), None);
            assert_eq!(watch.overdue(false, at(15 * S), S), None);
            assert_eq!(watch.overdue(true, at(15 * S), S), Some(Overdue::Work));
            watch.ran(Normal, at(16 * S));
            assert_eq!(watch.overdue(true, at(17 * S), S), None);
            // The next stop has its own ten seconds.
            watch.ran(StopWork(TooHot), at(20 * S));
            assert_eq!(watch.overdue(true, at(30 * S - 1), S), None);
            assert_eq!(watch.overdue(true, at(30 * S), S), Some(Overdue::Work));
        }
    }

    #[test]
    fn shown_temperatures_are_cut_off() {
        assert_eq!(tenths(84_999), (false, 84, 9));
        assert_eq!(tenths(85_000), (false, 85, 0));
        assert_eq!(tenths(40_250), (false, 40, 2));
        assert_eq!(tenths(-1_250), (true, 1, 2));
        assert_eq!(tenths(-99), (false, 0, 0));
    }

    #[test]
    fn the_orins_limits_are_in_order_and_below_the_firmwares() {
        assert!(L.resume < L.refuse && L.refuse < L.stop && L.stop < L.off && L.off < 105_000);
    }
}
