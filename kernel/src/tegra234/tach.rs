// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Whether the Orin's fan turns, without touching hardware directly.
//!
//! The fan sends two pulses per turn. The tachometer block measures how long
//! a fixed number of pulses takes, over and over, in ticks of its own clock.
//! One register holds the last result:
//!
//! | Bits | Meaning |
//! |---|---|
//! | 18:0 | length of the measurement in ticks, minus one |
//! | 24 | the counter overflowed: no pulse in time. Writing 1 clears it |
//! | 26:25 | how many pulses one measurement covers: 1, 2, 4 or 8 |
//!
//! Owners of this board family report results that are too high, up to twice
//! the real speed, sometimes for half of all samples. So the number is a hint
//! and nothing more. [`Speed`] goes by the median of five and answers one
//! question: does it turn? A fan that stands still sends no pulses at all.
//!
//! Facts from NVIDIA's public driver for this block and the chip's device
//! tree. As with the PWM, the clock comes before the first access.

use super::bpmp::{Channel, Client, Error, Request};
use super::{CLK_TACH0, CLK_TACH0_HZ, RESET_TACH0};
use crate::thermal::Rotation;

const PULSES_PER_TURN: u32 = 2;
/// Two pulses per measurement, so that one covers a whole turn: the two
/// halves of a turn need not be equally long.
const WINDOW: u32 = 1;
const WINDOW_SHIFT: u32 = 25;
const WINDOW_MASK: u32 = 0b11 << WINDOW_SHIFT;
const OVERFLOW: u32 = 1 << 24;
const PERIOD: u32 = 0x7_FFFF;

/// Speeds that count as turning. The fan always runs at full duty, where
/// even a slow one makes thousands of turns; anything outside is a fan in
/// trouble, or noise on the wire.
const TURNING: core::ops::RangeInclusive<u32> = 500..=30_000;

/// How often to look, so that the median covers about a second.
pub const SAMPLES_PER_SECOND: u64 = 5;
/// Most looks it takes to settle a doubt: four until a cleared overflow would
/// be back, and four more for five samples; two spare.
pub const SETTLE_LOOKS: usize = 10;
/// Seconds without rotation before the alarm, and with it before the end of
/// the alarm.
const ALARM_SECONDS: u64 = 5;

/// Turns per minute, or 0 if the register holds no valid measurement.
pub const fn rpm(value: u32, clock_hz: u32) -> u32 {
    let period = value & PERIOD;
    if value & OVERFLOW != 0 || period == 0 || period == PERIOD {
        return 0;
    }
    let pulses = 1 << ((value & WINDOW_MASK) >> WINDOW_SHIFT);
    let rpm = 60 * clock_hz as u64 * pulses / ((period as u64 + 1) * PULSES_PER_TURN as u64);
    if rpm > u32::MAX as u64 {
        u32::MAX
    } else {
        rpm as u32
    }
}

/// The tachometer's result register.
pub trait Tach {
    fn read(&mut self) -> u32;
    fn write(&mut self, value: u32);
}

/// Why rotation cannot be checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartError {
    /// What was asked, and how it failed. The register was not touched.
    Bpmp(&'static str, Error),
    /// The clock runs at a rate that makes no sense. Register not touched.
    Rate(u64),
    /// The register does not keep the setting, and reads this.
    ReadBack(u32),
}

/// Turn the block's clock on and set it up. Returns the clock's rate.
pub fn start<C: Channel>(bpmp: &mut Client<C>, tach: &mut impl Tach) -> Result<u32, StartError> {
    let failed = |what| move |e| StartError::Bpmp(what, e);
    bpmp.request(Request::ClockEnable(CLK_TACH0))
        .map_err(failed("clock on"))?;
    // As for the fan: what counts is the rate it reports next.
    match bpmp.request(Request::SetClockRate(CLK_TACH0, CLK_TACH0_HZ)) {
        Ok(_) | Err(Error::Refused(_)) => {}
        Err(e) => return Err(StartError::Bpmp("set clock rate", e)),
    }
    bpmp.request(Request::ResetModule(RESET_TACH0))
        .map_err(failed("reset"))?;
    let rate = bpmp
        .clock_rate(CLK_TACH0)
        .map_err(failed("read clock rate"))?;
    // The measurement is relative to this clock, so it need not be exact.
    if !(CLK_TACH0_HZ / 2..=CLK_TACH0_HZ * 2).contains(&rate) {
        return Err(StartError::Rate(rate));
    }

    let value = tach.read();
    tach.write(value & !WINDOW_MASK | WINDOW << WINDOW_SHIFT | OVERFLOW);
    let value = tach.read();
    // All ones is what a block that does not answer looks like.
    if value == u32::MAX || value & WINDOW_MASK != WINDOW << WINDOW_SHIFT {
        return Err(StartError::ReadBack(value));
    }
    Ok(rate as u32)
}

const SAMPLES: usize = 5;

/// Looks at the register again and again, and draws the conclusion.
///
/// Two things make this more than a median:
/// - After an overflow was cleared, the register may go on showing the last
///   good length until the counter overflows again, half a second later.
///   Nothing it shows before that is believed.
/// - Under load, looks are as far apart as operators are long. Samples from
///   before such a gap say nothing about now, and three operators more until
///   the median turns would be too late. See [`Speed::is_unsure`].
pub struct Speed {
    clock_hz: u32,
    /// Turns per minute and the time, oldest first.
    samples: [(u32, u64); SAMPLES],
    taken: usize,
    looked: u64,
    /// When an overflow was last cleared, and whether it was news: a flag
    /// found after a gap may be from any time in it.
    cleared: Option<(u64, bool)>,
    unsure: bool,
    /// The last look before the first gap since the fan was seen turning.
    gap_from: Option<u64>,
    /// What the median says, and since when.
    turns: Option<bool>,
    since: u64,
    rotation: Rotation,
}

impl Speed {
    pub const fn new(clock_hz: u32, now: u64) -> Self {
        Self {
            clock_hz,
            samples: [(0, 0); SAMPLES],
            taken: 0,
            looked: now,
            cleared: None,
            unsure: false,
            gap_from: None,
            turns: None,
            since: 0,
            rotation: Rotation::NotChecked,
        }
    }

    /// Whether it is time for the next look.
    pub fn is_due(&self, now: u64, second: u64) -> bool {
        now.wrapping_sub(self.looked) >= second / SAMPLES_PER_SECOND
    }

    /// After a gap the first look did not show a turning fan. Look again
    /// until this is settled, at the usual distance; it takes at most
    /// [`SETTLE_LOOKS`].
    pub fn is_unsure(&self) -> bool {
        self.unsure
    }

    /// Take a sample. `second` is the number of counts in one.
    pub fn look(&mut self, tach: &mut impl Tach, now: u64, second: u64) {
        let value = tach.read();
        if now.wrapping_sub(self.looked) > second {
            self.gap_from.get_or_insert(self.looked);
            self.taken = 0;
            self.unsure = true;
        }
        let fresh = self.taken > 0 || !self.unsure || self.cleared_lately(now, second);
        self.looked = now;
        let rpm = if value & OVERFLOW != 0 {
            tach.write(value);
            self.cleared = Some((now, fresh));
            if !fresh {
                return;
            }
            0
        } else if self.cleared_lately(now, second) {
            match self.cleared {
                Some((_, true)) => 0,
                _ => return,
            }
        } else {
            rpm(value, self.clock_hz)
        };
        self.add(rpm, now, second);
    }

    /// Whether the counter has not had the time to overflow again: 2^19
    /// ticks, 0.52 s.
    fn cleared_lately(&self, now: u64, second: u64) -> bool {
        self.cleared
            .is_some_and(|(at, _)| now.wrapping_sub(at) < second * 7 / 10)
    }

    fn add(&mut self, rpm: u32, now: u64, second: u64) {
        if self.unsure && self.taken == 0 && TURNING.contains(&rpm) {
            // It turns, so one look is enough: a still fan has no pulses.
            self.samples = [(rpm, now); SAMPLES];
            self.taken = SAMPLES;
        } else {
            self.samples.rotate_left(1);
            self.samples[SAMPLES - 1] = (rpm, now);
            self.taken = (self.taken + 1).min(SAMPLES);
        }
        let Some(median) = self.rpm() else {
            return;
        };
        self.unsure = false;
        let turns = TURNING.contains(&median);
        if self.turns != Some(turns) {
            self.turns = Some(turns);
            // It began with the oldest sample that says so. A fan that
            // stopped during a gap may have done so right at its start.
            let oldest = self
                .samples
                .iter()
                .find(|(rpm, _)| TURNING.contains(rpm) == turns)
                .map_or(now, |(_, time)| *time);
            self.since = match self.gap_from {
                Some(gap) if !turns => gap,
                _ => oldest,
            };
        }
        if turns {
            self.gap_from = None;
        }
        let long_enough = now.wrapping_sub(self.since) >= ALARM_SECONDS * second;
        self.rotation = match self.rotation {
            Rotation::Stopped if turns && long_enough => Rotation::Turning,
            Rotation::NotChecked if turns => Rotation::Turning,
            _ if !turns && long_enough => Rotation::Stopped,
            as_before => as_before,
        };
    }

    /// The median of the last five samples, once there are five.
    pub fn rpm(&self) -> Option<u32> {
        if self.taken < SAMPLES {
            return None;
        }
        let mut sorted = self.samples.map(|(rpm, _)| rpm);
        sorted.sort_unstable();
        Some(sorted[SAMPLES / 2])
    }

    pub fn rotation(&self) -> Rotation {
        self.rotation
    }
}

#[cfg(test)]
mod tests {
    use super::super::bpmp::tests::{client, Mood, Sim};
    use super::*;
    use alloc::vec::Vec;
    use Rotation::{NotChecked, Stopped, Turning};

    const HZ: u32 = CLK_TACH0_HZ as u32;

    #[test]
    fn speed_from_the_register() {
        // A value published for another chip with the same block: window 1,
        // 16426 + 1 ticks, shown there as 3691 turns per minute.
        assert_eq!(rpm(0x0200_402A, HZ), 3690);
        assert_eq!(rpm(1 << 25 | 10_104, HZ), 6000);
        // The same speed measured over 1, 4 and 8 pulses.
        assert_eq!(rpm(5051, HZ), 6000);
        assert_eq!(rpm(2 << 25 | 20_209, HZ), 6000);
        assert_eq!(rpm(3 << 25 | 40_420, HZ), 6000);
        // Other bits mean nothing.
        assert_eq!(rpm(0xF8F8_0000 | 1 << 25 | 10_104, HZ), 6000);
    }

    #[test]
    fn no_signal_and_overflow_are_no_speed() {
        for value in [0, PERIOD, OVERFLOW, OVERFLOW | PERIOD, u32::MAX] {
            assert_eq!(rpm(value, HZ), 0, "{value:#x}");
        }
        // The flag counts even beside a sensible length.
        assert_eq!(rpm(OVERFLOW | 1 << 25 | 10_104, HZ), 0);
        // The slowest and the fastest it can say.
        assert_eq!(rpm(1 << 25 | (PERIOD - 1), HZ), 115);
        assert_eq!(rpm(3 << 25 | 1, u32::MAX), u32::MAX);
        assert_eq!(rpm(1 << 25 | 5, 0), 0);
    }

    #[derive(Default)]
    struct FakeTach {
        value: u32,
        accesses: u32,
        written: Vec<u32>,
        stuck: bool,
    }

    impl Tach for FakeTach {
        fn read(&mut self) -> u32 {
            self.accesses += 1;
            self.value
        }
        fn write(&mut self, value: u32) {
            self.accesses += 1;
            self.written.push(value);
            if !self.stuck {
                // Writing 1 clears the flag, 0 leaves it.
                self.value = value & !OVERFLOW | self.value & !value & OVERFLOW;
            }
        }
    }

    #[test]
    fn clock_rate_and_reset_come_before_the_register() {
        let mut bpmp = client(Sim::new());
        let mut tach = FakeTach {
            // Flag set, window 4, and bits nobody documents.
            value: 0x8000_0000 | OVERFLOW | 2 << 25,
            ..Default::default()
        };
        assert_eq!(start(&mut bpmp, &mut tach), Ok(HZ));
        assert_eq!(tach.value, 0x8000_0000 | 1 << 25);
        // The last word of the last message is left over from the reset.
        let asked: Vec<_> = bpmp.sim().log.iter().map(|m| (m[0], m[2], m[3])).collect();
        assert_eq!(
            asked,
            [
                (22, 7 << 24 | 152, 0),
                (22, 2 << 24 | 152, 0),
                (20, 3, 95),
                (22, 1 << 24 | 152, 95)
            ]
        );
    }

    #[test]
    fn the_register_is_left_alone_unless_the_clock_runs() {
        for mood in [Mood::Silent, Mood::ResetsOnly, Mood::Refuses(-22)] {
            let mut sim = Sim::new();
            sim.mood = mood;
            let mut tach = FakeTach::default();
            let result = start(&mut client(sim), &mut tach);
            assert!(matches!(result, Err(StartError::Bpmp(..))), "{mood:?}");
            assert_eq!(tach.accesses, 0);
        }
        for rate in [0, 505_262, 2_021_053, u32::MAX as u64 + 1_010_526] {
            let mut sim = Sim::new();
            sim.tach_rate = rate;
            let mut tach = FakeTach::default();
            assert_eq!(
                start(&mut client(sim), &mut tach),
                Err(StartError::Rate(rate))
            );
            assert_eq!(tach.accesses, 0);
        }
    }

    #[test]
    fn a_register_that_does_not_answer_is_not_used() {
        for value in [0, u32::MAX, 2 << 25] {
            let mut tach = FakeTach {
                value,
                stuck: true,
                ..Default::default()
            };
            assert_eq!(
                start(&mut client(Sim::new()), &mut tach),
                Err(StartError::ReadBack(value))
            );
        }
    }

    const S: u64 = 1000;

    /// Feed one sample every 200 ms, and list when the answer changed.
    fn changes(speed: &mut Speed, start: u64, samples: &[u32]) -> Vec<(u64, Rotation)> {
        let mut found = Vec::new();
        speed.looked = start;
        for (i, rpm) in samples.iter().enumerate() {
            let before = speed.rotation();
            let after = i as u64 * S / SAMPLES_PER_SECOND;
            speed.add(*rpm, start.wrapping_add(after), S);
            if speed.rotation() != before {
                found.push((after, speed.rotation()));
            }
        }
        found
    }

    fn repeat(parts: &[(u32, usize)]) -> Vec<u32> {
        parts
            .iter()
            .flat_map(|(rpm, times)| core::iter::repeat_n(*rpm, *times))
            .collect()
    }

    #[test]
    fn the_median_ignores_two_wrong_samples() {
        let mut speed = Speed::new(HZ, 0);
        for rpm in [5000, 10_000, 5100] {
            speed.add(rpm, 0, S);
            assert_eq!((speed.rpm(), speed.rotation()), (None, NotChecked));
        }
        speed.add(0, 0, S);
        speed.add(4900, 0, S);
        assert_eq!((speed.rpm(), speed.rotation()), (Some(5000), Turning));
    }

    #[test]
    fn alarm_after_five_seconds_and_clear_after_five() {
        // Across the counter's wrap too.
        for start in [0, 7, u64::MAX - 6 * S] {
            let mut speed = Speed::new(HZ, 0);
            let samples = repeat(&[(5000, 10), (0, 40), (5000, 40)]);
            assert_eq!(
                changes(&mut speed, start, &samples),
                [(800, Turning), (7000, Stopped), (15_000, Turning)]
            );
        }
    }

    #[test]
    fn a_fan_that_never_turned_is_an_alarm() {
        let mut speed = Speed::new(HZ, 0);
        assert_eq!(
            changes(&mut speed, 0, &repeat(&[(0, 40)])),
            [(5000, Stopped)]
        );
    }

    #[test]
    fn short_stops_and_short_turns_change_nothing() {
        let mut speed = Speed::new(HZ, 0);
        let stop = repeat(&[(5000, 10), (0, 20), (5000, 10), (0, 20), (5000, 10)]);
        assert_eq!(changes(&mut speed, 0, &stop), [(800, Turning)]);
        let mut speed = Speed::new(HZ, 0);
        let turn = repeat(&[(0, 30), (5000, 20), (0, 10), (5000, 20), (0, 10)]);
        assert_eq!(changes(&mut speed, 0, &turn), [(5000, Stopped)]);
    }

    #[test]
    fn noise_does_not_hide_a_stopped_fan() {
        // Every fourth sample shows a speed that is not there.
        let mut samples = repeat(&[(5000, 10)]);
        samples.extend((0..40).map(|i| if i % 4 == 3 { 9000 } else { 0 }));
        let mut speed = Speed::new(HZ, 0);
        assert_eq!(
            changes(&mut speed, 0, &samples),
            [(800, Turning), (7000, Stopped)]
        );
        // Nor does a speed no such fan has.
        for impossible in [1, 499, 30_001, u32::MAX] {
            let mut speed = Speed::new(HZ, 0);
            let found = changes(&mut speed, 0, &repeat(&[(impossible, 40)]));
            assert_eq!(found, [(5000, Stopped)], "{impossible}");
        }
    }

    /// A fan and the register behind it. Pulses come while it turns; without
    /// any, the counter overflows 519 ms after the last one or after the
    /// flag was cleared.
    struct FanSim {
        time: u64,
        /// Turns from the first to the second time, and again from the third.
        turns: [u64; 3],
        /// Whether the length stays as it was when the counter overflows.
        keeps_length: bool,
        flag: bool,
        counting_from: u64,
        length: u32,
    }

    impl FanSim {
        fn new(turns: [u64; 3], keeps_length: bool) -> Self {
            Self {
                time: 0,
                turns,
                keeps_length,
                flag: false,
                counting_from: 0,
                length: 0,
            }
        }

        fn run_until(&mut self, time: u64) {
            while self.time < time {
                self.time += 1;
                let [from, to, again] = self.turns;
                if (from..to).contains(&self.time) || self.time >= again {
                    self.counting_from = self.time;
                    self.length = 10_104;
                } else if self.time - self.counting_from >= 519 {
                    self.flag = true;
                    self.counting_from = self.time;
                    if !self.keeps_length {
                        self.length = PERIOD;
                    }
                }
            }
        }
    }

    impl Tach for FanSim {
        fn read(&mut self) -> u32 {
            1 << 25 | self.length | if self.flag { OVERFLOW } else { 0 }
        }
        fn write(&mut self, value: u32) {
            if value & OVERFLOW != 0 {
                self.flag = false;
                self.counting_from = self.time;
            }
        }
    }

    /// Look as `heat` does, with this long between two chances to look.
    /// Returns when the answer changed.
    fn watch(sim: &mut FanSim, spacing: u64, end: u64) -> Vec<(u64, Rotation)> {
        let mut speed = Speed::new(HZ, sim.time);
        let mut found = Vec::new();
        let mut time = sim.time;
        while time < end {
            time += spacing;
            let before = speed.rotation();
            sim.run_until(time);
            if speed.is_due(time, S) {
                speed.look(sim, time, S);
                let mut looks = 0;
                while speed.is_unsure() {
                    looks += 1;
                    assert!(looks <= SETTLE_LOOKS);
                    time += S / SAMPLES_PER_SECOND;
                    sim.run_until(time);
                    speed.look(sim, time, S);
                }
            }
            if speed.rotation() != before {
                found.push((time, speed.rotation()));
            }
        }
        found
    }

    #[test]
    fn a_stopped_fan_is_found_whatever_the_register_shows() {
        const NEVER: u64 = u64::MAX;
        for keeps_length in [false, true] {
            for spacing in [
                1, 7, 150, 200, 230, 500, 900, 1000, 1001, 2000, 5000, 9000, 20_000,
            ] {
                let about = (keeps_length, spacing);
                let stop = 60_300;
                let mut sim = FanSim::new([0, stop, NEVER], keeps_length);
                let found = watch(&mut sim, spacing, 200_000);
                assert_eq!(found.len(), 2, "{about:?} {found:?}");
                assert_eq!(found[0].1, Turning, "{about:?}");
                let (at, what) = found[1];
                assert_eq!(what, Stopped, "{about:?}");
                // Five seconds, the time to notice, and at most one operator.
                let took = at - stop;
                assert!(took <= 7200 + spacing, "{about:?}: {took} ms");
                if spacing <= 1000 {
                    assert!(took >= 5000, "{about:?}: {took} ms");
                }
            }
        }
    }

    #[test]
    fn a_turning_fan_never_raises_the_alarm() {
        for spacing in [1, 200, 999, 1001, 5000, 20_000] {
            // With and without a short stop, which leaves the flag set.
            for turns in [[0, u64::MAX, u64::MAX], [0, 60_300, 61_300]] {
                for keeps_length in [false, true] {
                    let mut sim = FanSim::new(turns, keeps_length);
                    let found = watch(&mut sim, spacing, 200_000);
                    assert_eq!(found.len(), 1, "{spacing} {found:?}");
                    assert_eq!(found[0].1, Turning);
                }
            }
        }
    }

    #[test]
    fn the_alarm_ends_when_the_fan_turns_for_five_seconds() {
        for keeps_length in [false, true] {
            let mut sim = FanSim::new([0, 10_000, 30_000], keeps_length);
            let found = watch(&mut sim, 1, 60_000);
            let what: Vec<_> = found.iter().map(|f| f.1).collect();
            assert_eq!(what, [Turning, Stopped, Turning]);
            assert!((35_000..36_500).contains(&found[2].0), "{found:?}");
        }
    }

    #[test]
    fn an_overflow_flag_is_cleared() {
        let mut tach = FakeTach {
            value: OVERFLOW | 1 << 25 | 10_104,
            ..Default::default()
        };
        Speed::new(HZ, 0).look(&mut tach, 200, S);
        assert_eq!(tach.value, 1 << 25 | 10_104);
    }
}
