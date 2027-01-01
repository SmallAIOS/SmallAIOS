// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The limits at the module's input while a rate is raised (OpenSpec
//! `orin-llm-speed-v1`, design decisions 15 and 19, task 9.3).
//!
//! This is the plan's limits table, and the only place where it is written
//! down in code. [`Watch::look`] is a pure function of the looks and the
//! time: it reads no sensor and sends nothing. Whoever raises a rate hands it
//! every look and does what it says.
//!
//! | Sign | Target stages | Result |
//! |---|---|---|
//! | Power or current, one look | above 12 W or 2.4 A | fall back |
//! | Rise against the step before, same load | more than 3 W | fall back |
//! | Voltage | below 4.75 V | fall back |
//! | Temperature | 70 °C or more | fall back |
//! | The sensor | two looks in a row fail | fall back |
//! | Time | no look for as long as two take (half a second) | fall back |
//! | Power or current, one look | 25 W or 4.8 A | stop, call the person |
//! | Temperature | 85 °C | stop, call the person |
//!
//! The stop limits are the module's own documented limits. No stage may raise
//! them: [`Limits::full`] cannot.

/// Voltage and current at the module's input (`VDD_IN`), one sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Power {
    pub millivolts: u32,
    pub milliamps: u32,
}

impl Power {
    pub const fn milliwatts(&self) -> u32 {
        (self.millivolts as u64 * self.milliamps as u64 / 1000) as u32
    }
}

/// One look: what could be read. `None` is "unknown", never an old value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    pub power: Option<Power>,
    /// The chip's temperature in thousandths of a degree Celsius.
    pub millidegrees: Option<i32>,
}

/// The module's documented limits (NVIDIA's guide and staff answer, in the
/// sources table of the design): 25 W on average, 4.8 A as the comparison's
/// script uses it below the 5 A of the input, and the gate's 85 °C.
pub const STOP_MILLIWATTS: u32 = 25_000;
pub const STOP_MILLIAMPS: u32 = 4_800;
pub const STOP_MILLIDEGREES: i32 = 85_000;
/// Looks are due four times a second.
pub const LOOKS_PER_SECOND: u64 = 4;

/// After this many looks in a row that showed no power, the sensor is given
/// up for the boot where no rate is raised. Each such look costs a reset of
/// the bus controller, and a sensor that stayed silent for two seconds is not
/// expected back. Where a rate is raised, two in a row are already a fall back.
pub const GIVE_UP_AFTER: u32 = 10;

/// Counts the looks in a row that showed no power.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Silence(u32);

impl Silence {
    pub const fn new() -> Self {
        Self(0)
    }

    /// One more look.
    pub fn look(&mut self, showed_power: bool) {
        self.0 = if showed_power {
            0
        } else {
            self.0.saturating_add(1)
        };
    }

    /// Whether the sensor is given up.
    pub const fn is_final(&self) -> bool {
        self.0 >= GIVE_UP_AFTER
    }
}

/// The figures of one kind of stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Fall back above this, in one look.
    pub milliwatts: u32,
    pub milliamps: u32,
    /// Fall back on a rise above this against the step before.
    pub rise_milliwatts: u32,
    /// Fall back below this.
    pub millivolts: u32,
    /// Fall back at this or above.
    pub millidegrees: i32,
}

impl Limits {
    /// The target stages, T1 to T5 (design decision 15; owner decision 11).
    pub const TARGET: Self = Self {
        milliwatts: 12_000,
        milliamps: 2_400,
        rise_milliwatts: 3_000,
        millivolts: 4_750,
        millidegrees: 70_000,
    };

    /// The full-performance stages (design decision 19), from Linux's
    /// reading in its 25W mode for the same kind of run: its highest look and
    /// its rise from idle to load. None if that reading is itself above the
    /// plan's limit for it: then no such stage is offered.
    pub const fn full(
        linux_milliwatts: u32,
        linux_milliamps: u32,
        linux_rise: u32,
    ) -> Option<Self> {
        /// Four fifths of the module's average limit, and of 5 A.
        const MOST_MILLIWATTS: u32 = STOP_MILLIWATTS / 5 * 4;
        const MOST_MILLIAMPS: u32 = 4_000;
        const MOST_RISE: u32 = 5_000;
        if linux_milliwatts > MOST_MILLIWATTS || linux_milliamps > MOST_MILLIAMPS {
            return None;
        }
        Some(Self {
            milliwatts: lower(MOST_MILLIWATTS, linux_milliwatts / 2 * 3),
            milliamps: lower(MOST_MILLIAMPS, linux_milliamps / 2 * 3),
            rise_milliwatts: lower(MOST_RISE, linux_rise),
            ..Self::TARGET
        })
    }
}

// Falling back comes before stopping, whatever the stage.
const _: () = assert!(
    Limits::TARGET.milliwatts < STOP_MILLIWATTS
        && Limits::TARGET.milliamps < STOP_MILLIAMPS
        && Limits::TARGET.millidegrees < STOP_MILLIDEGREES
);

/// Which row of the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sign {
    Power,
    Current,
    Rise,
    Voltage,
    Heat,
    /// Two looks in a row failed.
    Sensor,
    /// The sensor answered, and for this many milliseconds nobody looked:
    /// as long as two looks take, or longer.
    Late {
        ms: u32,
    },
}

impl Sign {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Power => "power at the module's input",
            Self::Current => "current at the module's input",
            Self::Rise => "rise of power against the step before",
            Self::Voltage => "voltage at the module's input",
            Self::Heat => "temperature",
            Self::Sensor => "two looks in a row failed",
            Self::Late { .. } => "no look came in time, which says nothing about the sensor",
        }
    }

    /// A bit of its own, to tell each sign once. Bit 7 is nobody's.
    pub const fn bit(&self) -> u8 {
        match self {
            Self::Power => 1,
            Self::Current => 1 << 1,
            Self::Rise => 1 << 2,
            Self::Voltage => 1 << 3,
            Self::Heat => 1 << 4,
            Self::Sensor => 1 << 5,
            Self::Late { .. } => 1 << 6,
        }
    }
}

/// The name, and for a look that came late how long there was none.
impl core::fmt::Display for Sign {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.name())?;
        match self {
            Self::Late { ms } => write!(f, ", none for {ms} ms"),
            _ => Ok(()),
        }
    }
}

const fn lower(a: u32, b: u32) -> u32 {
    if a < b {
        a
    } else {
        b
    }
}

/// What a look means for the stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Within,
    /// Ask for the rate before; the stage has not passed.
    FallBack(Sign),
    /// As well: no new work, and call the person to cut the power.
    Stop(Sign),
}

/// Judges the looks of one stage, step by step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Watch {
    limits: Limits,
    /// Looks that failed, in a row.
    failed: u32,
    /// The highest power of the step before, if it was looked at.
    before: Option<u32>,
    /// The highest look of this step.
    highest: Option<Power>,
    /// When the last look came, and the longest wait for one.
    last: Option<u64>,
    longest_gap: u64,
    looks: u32,
    /// In this step: looks that showed both power and temperature, and looks
    /// that did not.
    seen: u32,
    unknown: u32,
}

impl Watch {
    pub const fn new(limits: Limits) -> Self {
        Self {
            limits,
            failed: 0,
            before: None,
            highest: None,
            last: None,
            longest_gap: 0,
            looks: 0,
            seen: 0,
            unknown: 0,
        }
    }

    pub const fn limits(&self) -> Limits {
        self.limits
    }

    /// The look with the most power in this step.
    pub const fn highest(&self) -> Option<Power> {
        self.highest
    }

    pub const fn looks(&self) -> u32 {
        self.looks
    }

    /// The longest time between two looks, in counts.
    pub const fn longest_gap(&self) -> u64 {
        self.longest_gap
    }

    /// Whether this step was looked at, and every look of it showed both
    /// power and temperature. A step that follows needs that: a look that
    /// failed is unknown, not within the limits.
    pub const fn step_was_seen(&self) -> bool {
        self.seen > 0 && self.unknown == 0
    }

    /// A step begins at `now`: what was seen so far is "the step before".
    pub fn next_step(&mut self, now: u64) {
        self.seen = 0;
        self.unknown = 0;
        if let Some(highest) = self.highest.take() {
            self.before = Some(highest.milliwatts());
        }
        self.last = Some(now);
        self.failed = 0;
    }

    /// Judge one look, made at `now`, a counter of `frequency` counts a second.
    pub fn look(&mut self, look: Look, now: u64, frequency: u64) -> Verdict {
        self.looks += 1;
        // A look that came too late is a look that was not made.
        let due = frequency / LOOKS_PER_SECOND;
        let gap = self.last.map_or(0, |last| now.wrapping_sub(last));
        self.last = Some(now);
        self.longest_gap = self.longest_gap.max(gap);
        let late = gap >= 2 * due && due != 0;
        if look.power.is_some() && look.millidegrees.is_some() {
            self.seen += 1;
        } else {
            self.unknown += 1;
        }

        if let Some(power) = look.power {
            if self
                .highest
                .is_none_or(|h| power.milliwatts() > h.milliwatts())
            {
                self.highest = Some(power);
            }
        }
        // The module's own limits first: they stop.
        if let Some(power) = look.power {
            if power.milliwatts() >= STOP_MILLIWATTS {
                return Verdict::Stop(Sign::Power);
            }
            if power.milliamps >= STOP_MILLIAMPS {
                return Verdict::Stop(Sign::Current);
            }
        }
        if look.millidegrees.is_some_and(|t| t >= STOP_MILLIDEGREES) {
            return Verdict::Stop(Sign::Heat);
        }
        // Then ours.
        if let Some(power) = look.power {
            if power.milliwatts() > self.limits.milliwatts {
                return Verdict::FallBack(Sign::Power);
            }
            if power.milliamps > self.limits.milliamps {
                return Verdict::FallBack(Sign::Current);
            }
            if self
                .before
                .is_some_and(|before| power.milliwatts() > before + self.limits.rise_milliwatts)
            {
                return Verdict::FallBack(Sign::Rise);
            }
            if power.millivolts < self.limits.millivolts {
                return Verdict::FallBack(Sign::Voltage);
            }
        }
        if look
            .millidegrees
            .is_some_and(|t| t >= self.limits.millidegrees)
        {
            return Verdict::FallBack(Sign::Heat);
        }
        if look.power.is_none() || look.millidegrees.is_none() {
            self.failed += 1;
        } else {
            self.failed = 0;
        }
        if self.failed >= 2 {
            return Verdict::FallBack(Sign::Sensor);
        }
        if late {
            // `late` needs a frequency above zero.
            let ms = u64::min(gap.saturating_mul(1000) / frequency, u32::MAX as u64) as u32;
            return Verdict::FallBack(Sign::Late { ms });
        }
        Verdict::Within
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HZ: u64 = 1000;

    fn look(millivolts: u32, milliamps: u32, millidegrees: i32) -> Look {
        Look {
            power: Some(Power {
                millivolts,
                milliamps,
            }),
            millidegrees: Some(millidegrees),
        }
    }

    /// One look into a fresh watch.
    fn one(look: Look) -> Verdict {
        Watch::new(Limits::TARGET).look(look, 0, HZ)
    }

    #[test]
    fn power_is_volts_times_amperes() {
        // As `check` read it under Linux.
        let power = Power {
            millivolts: 5_064,
            milliamps: 1_016,
        };
        assert_eq!(power.milliwatts(), 5_145);
    }

    /// Each row of the table at its edge: the last value within, the first
    /// beyond.
    #[test]
    fn every_row_of_the_table_at_its_edge() {
        use Sign::*;
        use Verdict::*;
        // Power: 12 W is within, the next milliwatt is not. 5 V keeps the
        // current below its own limit.
        assert_eq!(one(look(5_000, 2_400, 40_000)), Within);
        assert_eq!(one(look(5_005, 2_398, 40_000)), FallBack(Power));
        // Current: 2.4 A is within, 2.401 A is not. 4.8 V keeps the power
        // below its limit.
        assert_eq!(one(look(4_800, 2_400, 40_000)), Within);
        assert_eq!(one(look(4_800, 2_401, 40_000)), FallBack(Current));
        // Voltage: 4.75 V is within, 4.749 V is not.
        assert_eq!(one(look(4_750, 1_000, 40_000)), Within);
        assert_eq!(one(look(4_749, 1_000, 40_000)), FallBack(Voltage));
        // Temperature: 69.999 is within, 70 is not.
        assert_eq!(one(look(5_000, 1_000, 69_999)), Within);
        assert_eq!(one(look(5_000, 1_000, 70_000)), FallBack(Heat));
        // The module's own limits stop: 25 W, 4.8 A, 85 °C. The value just
        // below each only falls back.
        assert_eq!(one(look(5_000, 4_999, 40_000)), Stop(Current));
        assert_eq!(one(look(5_300, 4_717, 40_000)), Stop(Power));
        assert_eq!(one(look(5_300, 4_716, 40_000)), FallBack(Power));
        assert_eq!(one(look(4_000, 4_800, 40_000)), Stop(Current));
        assert_eq!(one(look(4_000, 4_799, 40_000)), FallBack(Power));
        assert_eq!(one(look(5_000, 1_000, 85_000)), Stop(Heat));
        assert_eq!(one(look(5_000, 1_000, 84_999)), FallBack(Heat));
        // A stop counts before a fall back, also when the power is unknown.
        let hot = Look {
            power: None,
            millidegrees: Some(85_000),
        };
        assert_eq!(one(hot), Stop(Heat));
    }

    #[test]
    fn the_rise_is_judged_against_the_step_before() {
        let mut watch = Watch::new(Limits::TARGET);
        watch.next_step(0);
        // The step before: 5.0 W and 5.5 W. Nothing to compare with yet, so
        // even a large first look is within.
        assert_eq!(
            watch.look(look(5_000, 1_000, 40_000), 100, HZ),
            Verdict::Within
        );
        assert_eq!(
            watch.look(look(5_000, 1_100, 40_000), 200, HZ),
            Verdict::Within
        );
        assert_eq!(watch.highest().unwrap().milliwatts(), 5_500);
        watch.next_step(300);
        assert_eq!(watch.highest(), None);
        // 3 W more than its highest look is within, a milliwatt more is not.
        assert_eq!(
            watch.look(look(5_000, 1_700, 40_000), 400, HZ),
            Verdict::Within
        );
        assert_eq!(
            watch.look(look(5_005, 1_699, 40_000), 500, HZ),
            Verdict::FallBack(Sign::Rise)
        );
        // The next step is judged against this one's highest look, 8.503 W,
        // and a step without a look leaves that in force.
        watch.next_step(600);
        watch.next_step(700);
        assert_eq!(
            watch.look(look(5_000, 2_300, 40_000), 800, HZ),
            Verdict::Within
        );
        assert_eq!(
            watch.look(look(5_000, 2_301, 40_000), 900, HZ),
            Verdict::FallBack(Sign::Rise)
        );
    }

    #[test]
    fn two_failed_looks_in_a_row_fall_back() {
        let blind = Look {
            power: None,
            millidegrees: Some(40_000),
        };
        let cold = Look {
            power: Some(Power {
                millivolts: 5_000,
                milliamps: 1_000,
            }),
            millidegrees: None,
        };
        let good = look(5_000, 1_000, 40_000);
        let mut watch = Watch::new(Limits::TARGET);
        let mut now = 0;
        let mut next = |watch: &mut Watch, look| {
            now += 200;
            watch.look(look, now, HZ)
        };
        // One failed look is not yet a limit, of either kind.
        assert_eq!(next(&mut watch, blind), Verdict::Within);
        assert_eq!(next(&mut watch, good), Verdict::Within);
        assert_eq!(next(&mut watch, cold), Verdict::Within);
        assert_eq!(next(&mut watch, good), Verdict::Within);
        // Two are, also one of each kind.
        assert_eq!(next(&mut watch, blind), Verdict::Within);
        assert_eq!(next(&mut watch, cold), Verdict::FallBack(Sign::Sensor));
        assert_eq!(watch.looks(), 6);
    }

    #[test]
    fn ten_failed_looks_in_a_row_and_no_fewer_give_the_sensor_up() {
        let mut silence = Silence::new();
        assert!(!silence.is_final());
        for _ in 0..9 {
            silence.look(false);
            assert!(!silence.is_final());
        }
        // One good look, and the count begins anew.
        silence.look(true);
        for _ in 0..9 {
            silence.look(false);
            assert!(!silence.is_final());
        }
        silence.look(false);
        assert!(silence.is_final());
    }

    #[test]
    fn a_look_that_comes_too_late_falls_back_and_says_how_late() {
        let good = look(5_000, 1_000, 40_000);
        let mut watch = Watch::new(Limits::TARGET);
        watch.next_step(0);
        assert_eq!(watch.look(good, 250, HZ), Verdict::Within);
        // Just under two periods is within; two periods are not.
        assert_eq!(watch.look(good, 749, HZ), Verdict::Within);
        assert_eq!(
            watch.look(good, 1_249, HZ),
            Verdict::FallBack(Sign::Late { ms: 500 })
        );
        assert_eq!(watch.longest_gap(), 500);
        // The counter may wrap.
        let mut watch = Watch::new(Limits::TARGET);
        watch.next_step(u64::MAX - 100);
        assert_eq!(watch.look(good, 100, HZ), Verdict::Within);
        // The sensor's own failure is named before the time.
        let blind = Look {
            power: None,
            ..good
        };
        let mut watch = Watch::new(Limits::TARGET);
        assert_eq!(watch.look(blind, 0, HZ), Verdict::Within);
        assert_eq!(watch.look(blind, 900, HZ), Verdict::FallBack(Sign::Sensor));
    }

    #[test]
    fn every_sign_has_its_own_bit_and_a_late_look_names_the_gap() {
        let signs = [
            Sign::Power,
            Sign::Current,
            Sign::Rise,
            Sign::Voltage,
            Sign::Heat,
            Sign::Sensor,
            Sign::Late { ms: 568 },
        ];
        let all = signs.iter().fold(0, |all, sign| {
            assert_eq!((sign.bit().count_ones(), all & sign.bit()), (1, 0));
            all | sign.bit()
        });
        assert_eq!(all, 0x7F);
        assert_eq!(
            alloc::format!("{}", signs[6]),
            "no look came in time, which says nothing about the sensor, none for 568 ms"
        );
        assert_eq!(alloc::format!("{}", signs[5]), "two looks in a row failed");
    }

    #[test]
    fn full_performance_limits_follow_linuxs_reading_and_never_pass_the_modules() {
        // 10 W and 2 A under Linux, a rise of 4 W: one and a half times.
        let limits = Limits::full(10_000, 2_000, 4_000).unwrap();
        assert_eq!(
            (limits.milliwatts, limits.milliamps, limits.rise_milliwatts),
            (15_000, 3_000, 4_000)
        );
        // Voltage and temperature do not move with the stage.
        assert_eq!(
            (limits.millivolts, limits.millidegrees),
            (Limits::TARGET.millivolts, Limits::TARGET.millidegrees)
        );
        // Capped at four fifths of the module's limit, and the rise at 5 W.
        let limits = Limits::full(18_000, 3_900, 9_000).unwrap();
        assert_eq!(
            (limits.milliwatts, limits.milliamps, limits.rise_milliwatts),
            (20_000, 4_000, 5_000)
        );
        // A reading under Linux above 20 W or 4 A: no such stage.
        assert_eq!(Limits::full(20_001, 2_000, 4_000), None);
        assert_eq!(Limits::full(10_000, 4_001, 4_000), None);
        assert!(Limits::full(20_000, 4_000, 0).is_some());
        // Whatever the reading, falling back comes before stopping.
        for milliwatts in (0..=20_000).step_by(500) {
            let limits = Limits::full(milliwatts, milliwatts / 5, 3_000).unwrap();
            assert!(limits.milliwatts < STOP_MILLIWATTS && limits.milliamps < STOP_MILLIAMPS);
            // And a stop is a stop with these limits too.
            let mut watch = Watch::new(limits);
            assert_eq!(
                watch.look(look(5_000, 5_000, 40_000), 0, HZ),
                Verdict::Stop(Sign::Power)
            );
        }
    }
}
