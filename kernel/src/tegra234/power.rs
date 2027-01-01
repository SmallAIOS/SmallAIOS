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
//! | Power or current, one look | above 16 W or 3.2 A | fall back |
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
//!
//! 16 W and 3.2 A are owner decision 23 of 2027-01-01. Before, these two were
//! 12 W and 2.4 A. They are for T1 to T5 only, and only
//! [`super::stage::Stage::limits`] hands them out.
//!
//! In a boot that raises nothing there is no rate to go back to. There
//! [`Border`] says what to tell of the table, and [`Tally`] counts the looks of
//! a load.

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
    /// The target stages, T1 to T5 and no other (design decision 15; owner
    /// decision 11, and 23 for the first two figures). Outside this module a
    /// stage gets them from [`super::stage::Stage::limits`].
    pub(super) const TARGET: Self = Self {
        milliwatts: 16_000,
        milliamps: 3_200,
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
            // Voltage and temperature alone: they do not move with the stage.
            ..Self::TARGET
        })
    }

    /// The rows of the table that one look alone can pass.
    fn passed(&self, look: &Look) -> Passed {
        let mut passed = Passed::NONE;
        if let Some(power) = look.power {
            passed.add_if(power.milliwatts() > self.milliwatts, Sign::Power);
            passed.add_if(power.milliamps > self.milliamps, Sign::Current);
            passed.add_if(power.millivolts < self.millivolts, Sign::Voltage);
        }
        let hot = look.millidegrees.is_some_and(|t| t >= self.millidegrees);
        passed.add_if(hot, Sign::Heat);
        passed
    }
}

/// The module's own limits that one look reaches.
fn stops(look: &Look) -> Passed {
    let mut stops = Passed::NONE;
    if let Some(power) = look.power {
        stops.add_if(power.milliwatts() >= STOP_MILLIWATTS, Sign::Power);
        stops.add_if(power.milliamps >= STOP_MILLIAMPS, Sign::Current);
    }
    let hot = look.millidegrees.is_some_and(|t| t >= STOP_MILLIDEGREES);
    stops.add_if(hot, Sign::Heat);
    stops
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

    /// A bit of its own. Where several rows are passed at once, the lowest is
    /// the one that a fall back names.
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

/// Several rows of the table at once.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Passed {
    bits: u8,
    /// The longest time without a look, if `Sign::Late` is one of them.
    late_ms: u32,
}

impl Passed {
    pub const NONE: Self = Self {
        bits: 0,
        late_ms: 0,
    };

    fn add_if(&mut self, is_passed: bool, sign: Sign) {
        if is_passed {
            self.bits |= sign.bit();
            if let Sign::Late { ms } = sign {
                self.late_ms = self.late_ms.max(ms);
            }
        }
    }

    pub const fn is_empty(&self) -> bool {
        self.bits == 0
    }

    pub const fn holds(&self, sign: Sign) -> bool {
        self.bits & sign.bit() != 0
    }

    fn and(self, other: Self) -> Self {
        Self {
            bits: self.bits | other.bits,
            late_ms: self.late_ms.max(other.late_ms),
        }
    }

    const fn without(self, other: Self) -> Self {
        Self {
            bits: self.bits & !other.bits,
            late_ms: self.late_ms,
        }
    }

    /// All of them, in the order of the table.
    pub fn signs(self) -> impl Iterator<Item = Sign> {
        [
            Sign::Power,
            Sign::Current,
            Sign::Rise,
            Sign::Voltage,
            Sign::Heat,
            Sign::Sensor,
            Sign::Late { ms: self.late_ms },
        ]
        .into_iter()
        .filter(move |sign| self.holds(*sign))
    }
}

/// Every name, with "and" between them.
impl core::fmt::Display for Passed {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        for (number, sign) in self.signs().enumerate() {
            if number > 0 {
                f.write_str(" and ")?;
            }
            write!(f, "{sign}")?;
        }
        Ok(())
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

/// Everything that one look means, not only the first row that it passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Judged {
    /// The module's own limits that it reaches: these stop.
    pub stops: Passed,
    /// The rows of the plan's table that it passes.
    pub passed: Passed,
    /// It showed both power and temperature.
    pub known: bool,
}

impl Judged {
    pub fn verdict(&self) -> Verdict {
        // The module's own limits first.
        match (self.stops.signs().next(), self.passed.signs().next()) {
            (Some(sign), _) => Verdict::Stop(sign),
            (None, Some(sign)) => Verdict::FallBack(sign),
            (None, None) => Verdict::Within,
        }
    }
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
        self.judge(look, now, frequency).verdict()
    }

    /// The same, with every row that the look passes.
    pub fn judge(&mut self, look: Look, now: u64, frequency: u64) -> Judged {
        self.looks += 1;
        // A look that came too late is a look that was not made.
        let due = frequency / LOOKS_PER_SECOND;
        let gap = self.last.map_or(0, |last| now.wrapping_sub(last));
        self.last = Some(now);
        self.longest_gap = self.longest_gap.max(gap);
        let late = gap >= 2 * due && due != 0;
        let known = look.power.is_some() && look.millidegrees.is_some();
        if known {
            self.seen += 1;
            self.failed = 0;
        } else {
            self.unknown += 1;
            self.failed = self.failed.saturating_add(1);
        }

        let mut passed = self.limits.passed(&look);
        if let Some(power) = look.power {
            if self
                .highest
                .is_none_or(|h| power.milliwatts() > h.milliwatts())
            {
                self.highest = Some(power);
            }
            let rose = self
                .before
                .is_some_and(|before| power.milliwatts() > before + self.limits.rise_milliwatts);
            passed.add_if(rose, Sign::Rise);
        }
        passed.add_if(self.failed >= 2, Sign::Sensor);
        if late {
            // `late` needs a frequency above zero.
            let ms = u64::min(gap.saturating_mul(1000) / frequency, u32::MAX as u64) as u32;
            passed.add_if(true, Sign::Late { ms });
        }
        Judged {
            stops: stops(&look),
            passed,
            known,
        }
    }
}

/// So many leavings of the table are told in a boot, each with its return.
/// Serial has to say other things, too.
pub const MOST_LEAVINGS_TOLD: u32 = 20;

/// What happened at the edge of the table with one look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum News {
    /// The looks left the table, with these rows passed.
    Left(Passed),
    /// They had left it, and pass rows that were not passed in this boot yet.
    Also(Passed),
    /// They are within it again: after so many looks, in which these rows
    /// were passed.
    Back { passed: Passed, looks: u32 },
}

/// Follows the looks out of the table and back in a boot where no rate is
/// raised, and says what of it to tell.
///
/// Told are the first [`MOST_LEAVINGS_TOLD`] leavings with their returns, and
/// whatever comes later when a row is passed for the first time in the boot,
/// again with the return. So there are never more than [`Border::MOST_LINES`]
/// lines, and no row is passed without a word. Every leaving is counted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Border {
    /// The rows passed since the looks left the table. None: they are within.
    now: Passed,
    /// Looks since then, those that showed nothing among them.
    looks: u32,
    /// This time is told, so its end is told as well.
    told: bool,
    /// The rows passed in this boot.
    ever: Passed,
    leavings: u32,
}

impl Border {
    /// Two lines for each leaving that is told, two for each of the seven rows
    /// that comes up later for the first time, and one that says that no more
    /// are told.
    pub const MOST_LINES: u32 = 2 * MOST_LEAVINGS_TOLD + 2 * 7 + 1;

    pub const fn new() -> Self {
        Self {
            now: Passed::NONE,
            looks: 0,
            told: false,
            ever: Passed::NONE,
            leavings: 0,
        }
    }

    /// How often the looks left the table, told or not.
    pub const fn leavings(&self) -> u32 {
        self.leavings
    }

    /// One more look. Returns what to tell of it, and whether to say now that
    /// from here on leavings are only counted.
    pub fn look(&mut self, judged: &Judged) -> (Option<News>, bool) {
        let passed = judged.passed;
        if passed.is_empty() {
            if self.now.is_empty() {
                return (None, false);
            }
            // A look that showed nothing is no return.
            if !judged.known {
                self.looks = self.looks.saturating_add(1);
                return (None, false);
            }
            let back = News::Back {
                passed: self.now,
                looks: self.looks,
            };
            self.now = Passed::NONE;
            return (self.told.then_some(back), false);
        }
        let first = passed.without(self.ever);
        self.ever = self.ever.and(passed);
        if self.now.is_empty() {
            self.leavings = self.leavings.saturating_add(1);
            self.now = passed;
            self.looks = 1;
            self.told = self.leavings <= MOST_LEAVINGS_TOLD || !first.is_empty();
            let ends = self.leavings == MOST_LEAVINGS_TOLD + 1;
            return (self.told.then_some(News::Left(passed)), ends);
        }
        self.now = self.now.and(passed);
        self.looks = self.looks.saturating_add(1);
        if first.is_empty() {
            return (None, false);
        }
        self.told = true;
        (Some(News::Also(first)), false)
    }
}

/// The looks of one load, counted from its beginning to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tally {
    limits: Limits,
    began: u64,
    last: u64,
    longest_gap: u64,
    looks: u32,
    failed: u32,
    /// Looks that showed power, and the sum of it.
    shown: u32,
    milliwatts: u64,
    highest: Option<Power>,
    above: [u32; 4],
}

impl Tally {
    /// The rows that are counted: those that one look alone can pass.
    pub const ROWS: [Sign; 4] = [Sign::Power, Sign::Current, Sign::Voltage, Sign::Heat];

    pub const fn new(limits: Limits, now: u64) -> Self {
        Self {
            limits,
            began: now,
            last: now,
            longest_gap: 0,
            looks: 0,
            failed: 0,
            shown: 0,
            milliwatts: 0,
            highest: None,
            above: [0; 4],
        }
    }

    fn gap(&mut self, now: u64) {
        self.longest_gap = self.longest_gap.max(now.wrapping_sub(self.last));
        self.last = now;
    }

    pub fn look(&mut self, look: &Look, now: u64) {
        self.gap(now);
        self.looks += 1;
        if look.power.is_none() || look.millidegrees.is_none() {
            self.failed += 1;
        }
        if let Some(power) = look.power {
            self.shown += 1;
            self.milliwatts += u64::from(power.milliwatts());
            if self
                .highest
                .is_none_or(|h| power.milliwatts() > h.milliwatts())
            {
                self.highest = Some(power);
            }
        }
        let passed = self.limits.passed(look);
        for (count, row) in self.above.iter_mut().zip(Self::ROWS) {
            *count += u32::from(passed.holds(row));
        }
    }

    /// The load is over at `now`, which also ends the last gap. Returns how
    /// many counts it took.
    pub fn end(&mut self, now: u64) -> u64 {
        self.gap(now);
        now.wrapping_sub(self.began)
    }

    pub const fn limits(&self) -> Limits {
        self.limits
    }

    pub const fn looks(&self) -> u32 {
        self.looks
    }

    /// Looks that did not show both power and temperature.
    pub const fn failed(&self) -> u32 {
        self.failed
    }

    /// In counts, and also from the load's beginning to the first look and
    /// from the last look to its end.
    pub const fn longest_gap(&self) -> u64 {
        self.longest_gap
    }

    /// The mean power of the looks that showed it.
    pub fn mean_milliwatts(&self) -> Option<u32> {
        self.milliwatts
            .checked_div(u64::from(self.shown))
            .map(|mean| mean as u32)
    }

    pub const fn highest(&self) -> Option<Power> {
        self.highest
    }

    /// How many looks passed each of [`Tally::ROWS`].
    pub const fn above(&self) -> [u32; 4] {
        self.above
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
        // Power: 16 W is within, the next milliwatt is not. 5 V and more keep
        // the current at or below its own limit.
        assert_eq!(one(look(5_000, 3_200, 40_000)), Within);
        let next = look(5_001, 3_200, 40_000);
        assert_eq!(next.power.unwrap().milliwatts(), 16_003);
        assert_eq!(one(next), FallBack(Power));
        let next = look(5_557, 2_880, 40_000);
        assert_eq!(next.power.unwrap().milliwatts(), 16_004);
        assert_eq!(one(next), FallBack(Power));
        let next = look(5_163, 3_099, 40_000);
        assert_eq!(next.power.unwrap().milliwatts(), 16_000);
        assert_eq!(one(next), Within);
        // Current: 3.2 A is within, 3.201 A is not. 4.8 V keeps the power
        // below its limit.
        assert_eq!(one(look(4_800, 3_200, 40_000)), Within);
        assert_eq!(one(look(4_800, 3_201, 40_000)), FallBack(Current));
        // What was measured on 2027-01-01 is within.
        assert_eq!(one(look(5_048, 2_632, 40_700)), Within);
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

    /// Every row that a look passes is given, and the verdict names the first.
    #[test]
    fn a_look_names_every_limit_it_passes() {
        let judge = |look| Watch::new(Limits::TARGET).judge(look, 0, HZ);
        let names = |passed: Passed| alloc::format!("{passed}");
        let both = judge(look(5_000, 3_201, 40_000));
        assert_eq!(both.verdict(), Verdict::FallBack(Sign::Power));
        assert_eq!(
            names(both.passed),
            "power at the module's input and current at the module's input"
        );
        assert!(both.stops.is_empty() && both.known);
        let current = judge(look(4_700, 3_201, 70_000));
        assert_eq!(current.verdict(), Verdict::FallBack(Sign::Current));
        assert_eq!(
            names(current.passed),
            "current at the module's input and voltage at the module's input and temperature"
        );
        // A stop tells every one of the module's limits that is reached.
        let stop = judge(look(5_300, 4_800, 85_000));
        assert_eq!(stop.verdict(), Verdict::Stop(Sign::Power));
        assert!(stop
            .stops
            .signs()
            .eq([Sign::Power, Sign::Current, Sign::Heat]));
        assert_eq!(names(judge(look(5_000, 1_000, 40_000)).passed), "");
    }

    /// A failed look between two others is one failed look, also if the one
    /// between them is outside the table.
    #[test]
    fn a_look_above_a_limit_is_no_failed_look() {
        let blind = Look {
            power: None,
            millidegrees: Some(40_000),
        };
        let high = look(5_000, 3_201, 40_000);
        let mut watch = Watch::new(Limits::TARGET);
        assert_eq!(watch.look(blind, 0, HZ), Verdict::Within);
        assert_eq!(watch.look(high, 200, HZ), Verdict::FallBack(Sign::Power));
        assert_eq!(watch.look(blind, 400, HZ), Verdict::Within);
        assert_eq!(watch.look(blind, 600, HZ), Verdict::FallBack(Sign::Sensor));
    }

    /// Hands looks to a watch and its border, five a second.
    struct Looks(Watch, Border, u64);

    impl Looks {
        fn new() -> Self {
            Self(Watch::new(Limits::TARGET), Border::new(), 0)
        }
        fn next(&mut self, look: Look) -> (Option<News>, bool) {
            self.2 += 200;
            let judged = self.0.judge(look, self.2, HZ);
            self.1.look(&judged)
        }
    }

    fn all_of(signs: &[Sign]) -> Passed {
        let mut all = Passed::NONE;
        for sign in signs {
            all.add_if(true, *sign);
        }
        all
    }

    #[test]
    fn leaving_returning_and_leaving_again_are_each_told() {
        use Sign::*;
        let good = look(5_000, 1_000, 40_000);
        let at_edge = look(5_000, 3_200, 40_000);
        let high = look(5_000, 3_208, 40_000);
        let low = look(4_700, 1_000, 40_000);
        let blind = Look {
            power: None,
            ..good
        };
        let none = (None, false);
        let mut looks = Looks::new();
        assert_eq!(looks.next(good), none);
        assert_eq!(looks.next(at_edge), none);
        // Out, with both limits at once; still out is no news.
        let both = all_of(&[Power, Current]);
        assert_eq!(looks.next(high), (Some(News::Left(both)), false));
        assert_eq!(looks.next(high), none);
        // A look that shows nothing is not a return.
        assert_eq!(looks.next(blind), none);
        let back = News::Back {
            passed: both,
            looks: 3,
        };
        assert_eq!(looks.next(at_edge), (Some(back), false));
        assert_eq!(looks.next(good), none);
        // And again, this time with another limit on the way.
        assert_eq!(looks.next(high), (Some(News::Left(both)), false));
        let voltage = all_of(&[Voltage]);
        assert_eq!(looks.next(low), (Some(News::Also(voltage)), false));
        assert_eq!(looks.next(high), none);
        let back = News::Back {
            passed: all_of(&[Power, Current, Voltage]),
            looks: 3,
        };
        assert_eq!(looks.next(good), (Some(back), false));
        // The sensor lost for two looks is a leaving like any other.
        assert_eq!(looks.next(blind), none);
        let lost = all_of(&[Sensor]);
        assert_eq!(looks.next(blind), (Some(News::Left(lost)), false));
        let back = News::Back {
            passed: lost,
            looks: 1,
        };
        assert_eq!(looks.next(good), (Some(back), false));
        // So is a look that came too late, which names the time.
        looks.2 += 400;
        let late = all_of(&[Late { ms: 600 }]);
        assert_eq!(looks.next(good), (Some(News::Left(late)), false));
        assert!(matches!(looks.next(good), (Some(News::Back { .. }), false)));
        assert_eq!(looks.1.leavings(), 4);
    }

    #[test]
    fn after_twenty_leavings_only_a_new_limit_is_told_and_all_are_counted() {
        let good = look(5_000, 1_000, 40_000);
        let high = look(5_000, 3_208, 40_000);
        let hot = look(5_000, 1_000, 70_000);
        let mut looks = Looks::new();
        for _ in 0..MOST_LEAVINGS_TOLD {
            assert!(matches!(looks.next(high), (Some(News::Left(_)), false)));
            assert!(matches!(looks.next(good), (Some(News::Back { .. }), false)));
        }
        // The next one says that the telling ends, once.
        assert_eq!(looks.next(high), (None, true));
        assert_eq!(looks.next(good), (None, false));
        assert_eq!(looks.next(high), (None, false));
        assert_eq!(looks.next(good), (None, false));
        // A limit that was never passed in this boot is told all the same,
        // with its return; the second time it is not.
        let heat = all_of(&[Sign::Heat]);
        assert_eq!(looks.next(hot), (Some(News::Left(heat)), false));
        assert!(matches!(looks.next(good), (Some(News::Back { .. }), false)));
        assert_eq!(looks.next(hot), (None, false));
        assert_eq!(looks.1.leavings(), MOST_LEAVINGS_TOLD + 4);
    }

    /// Whatever the looks show, serial gets no more lines than promised.
    #[test]
    fn the_number_of_lines_has_an_end() {
        let all = [
            look(5_000, 1_000, 40_000),
            look(5_100, 3_200, 40_000),
            look(4_800, 3_300, 40_000),
            look(4_700, 1_000, 40_000),
            look(5_000, 1_000, 70_000),
            look(5_300, 4_800, 85_000),
            Look {
                power: None,
                millidegrees: None,
            },
        ];
        // Any order, by a generator of Lehmer's; and the worst that is known:
        // every leaving told first, and then each other row on its own.
        let mut seed = 1u64;
        let mut looks = Looks::new();
        let mut lines = 0;
        for _ in 0..100_000 {
            seed = seed * 48_271 % 0x7FFF_FFFF;
            looks.2 += if seed % 97 == 0 { 400 } else { 0 };
            let (news, ends) = looks.next(all[(seed % 7) as usize]);
            lines += u32::from(news.is_some()) + u32::from(ends);
        }
        assert!(looks.1.leavings() > 10_000);
        assert!((2 * MOST_LEAVINGS_TOLD..=Border::MOST_LINES).contains(&lines));
        let mut looks = Looks::new();
        let mut lines = 0;
        for round in 0..1_000 {
            let bad = if round < MOST_LEAVINGS_TOLD {
                all[1]
            } else {
                all[2 + round as usize % 5]
            };
            for next in [bad, all[0]] {
                let (news, ends) = looks.next(next);
                lines += u32::from(news.is_some()) + u32::from(ends);
            }
        }
        assert!((2 * MOST_LEAVINGS_TOLD..=Border::MOST_LINES).contains(&lines));
    }

    #[test]
    fn a_tally_counts_the_looks_of_one_load() {
        let mut tally = Tally::new(Limits::TARGET, 1_000);
        assert_eq!((tally.mean_milliwatts(), tally.highest()), (None, None));
        let blind = Look {
            power: None,
            millidegrees: Some(40_000),
        };
        for (now, look) in [
            // 300 after the beginning.
            (1_300, look(5_000, 2_000, 40_000)),
            (1_500, look(5_000, 3_200, 40_000)),
            (1_700, look(5_000, 3_208, 40_000)),
            (1_900, look(4_700, 3_208, 70_000)),
            (2_100, blind),
        ] {
            tally.look(&look, now);
        }
        assert_eq!((tally.looks(), tally.failed()), (5, 1));
        assert_eq!(tally.longest_gap(), 300);
        // 10, 16, 16.04 and 15.077 W; the failed look is not in the mean.
        assert_eq!(
            tally.mean_milliwatts(),
            Some((10_000 + 16_000 + 16_040 + 15_077) / 4)
        );
        assert_eq!(tally.highest().unwrap().milliwatts(), 16_040);
        // Above 16 W, above 3.2 A, below 4.75 V, 70 °C or more.
        assert_eq!(tally.above(), [1, 2, 1, 1]);
        // The time from the last look to the end is a gap, too.
        assert_eq!(tally.end(2_500), 1_500);
        assert_eq!(tally.longest_gap(), 400);
    }
}
