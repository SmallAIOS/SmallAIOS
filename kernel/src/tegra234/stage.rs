// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The stage file, and the one way in which a rate is raised (OpenSpec
//! `orin-llm-speed-v1`, design decisions 9, 15 and 19).
//!
//! Nothing here reaches a register or the power controller. [`Rate`] and
//! [`Bench`] are the board; this file is the rules:
//!
//! - Without a line in the stage file nothing is asked for, and two lines are
//!   as good as none.
//! - A stage is offered only if this image holds it and the repository records
//!   that the stage before it passed.
//! - A rate is raised only in the listed steps, never above the stage's
//!   target, and a step is asked for only if "round rate" answers exactly it.
//! - After each step comes a steady load with looks at power and temperature,
//!   judged by [`super::power::Watch`].
//! - On any sign of the limits table the rate before is asked for and read
//!   back, by itself. After that no further answer or launch runs in the boot.
//! - A stage is not started twice in one boot.
//!
//! Stages T2 to T5 are built on [`Run`], one for each rate, and [`Readings`]
//! says what a boot must have read itself before one of them may act. The
//! full-performance stages F1 to F5 are refused by [`offer`], whatever an
//! image holds: they wait for a reading of Linux in its 25W mode.

use super::bpmp::Error;
use super::power::{Limits, Look, Power, Sign, Verdict, Watch};

/// Longest stage file that is read.
pub const MAX_STAGE_FILE: usize = 256;
/// The steady load after each step, in seconds.
pub const LOAD_SECONDS: u64 = 10;
/// Looks while a rate is raised come this often: one more than the plan's
/// four a second, so that a slow look is not at once a late one.
pub const LOOKS_PER_SECOND: u64 = 5;
/// How often, once a second, a rate that moves by itself is read after it was
/// given back, before the stage says that nobody confirmed it. In the one
/// source there is the memory took 3.8 s to come down; this is more than twice
/// as long.
pub const BACK_READS: u32 = 10;

/// Nothing above these is asked for by any image of this change, whatever
/// the file says: the rates Linux ran at in its 15W mode.
pub const TARGET_GPC_MHZ: u32 = 612;
pub const TARGET_MEMORY_MHZ: u32 = 2133;
pub const TARGET_CPU_KHZ: u32 = 1_420_800;
/// Never asked for, by the owner's rule.
pub const NEVER_GPC_MHZ: u32 = 1173;

/// The stages of the plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Read and print; nothing changes.
    T0,
    /// The module's power sensor.
    T1,
    /// The memory held at 2133 MHz.
    T2,
    /// The working core at 1420.8 MHz.
    T3,
    /// The GPU with two units, and its clock in steps.
    T4,
    /// All three at the target.
    T5,
    F1,
    F2,
    F3,
    F4,
    F5,
}

impl Stage {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::T0 => "t0",
            Self::T1 => "t1",
            Self::T2 => "t2",
            Self::T3 => "t3",
            Self::T4 => "t4",
            Self::T5 => "t5",
            Self::F1 => "f1",
            Self::F2 => "f2",
            Self::F3 => "f3",
            Self::F4 => "f4",
            Self::F5 => "f5",
        }
    }

    const ALL: [Self; 11] = [
        Self::T0,
        Self::T1,
        Self::T2,
        Self::T3,
        Self::T4,
        Self::T5,
        Self::F1,
        Self::F2,
        Self::F3,
        Self::F4,
        Self::F5,
    ];

    /// The stage that must be recorded as passed on the board before this
    /// one is offered.
    pub const fn before(&self) -> Option<Self> {
        match self {
            Self::T0 => None,
            Self::T1 => Some(Self::T0),
            Self::T2 => Some(Self::T1),
            Self::T3 => Some(Self::T2),
            Self::T4 => Some(Self::T3),
            Self::T5 => Some(Self::T4),
            Self::F1 => Some(Self::T5),
            Self::F2 => Some(Self::F1),
            Self::F3 => Some(Self::F2),
            Self::F4 => Some(Self::F3),
            Self::F5 => Some(Self::F4),
        }
    }

    /// Whether it changes a rate, a number of units or a number of cores.
    pub const fn changes_a_rate(&self) -> bool {
        !matches!(self, Self::T0 | Self::T1)
    }

    /// The limits table of this stage. The figures of the target stages are for
    /// T1 to T5 and for nobody else (owner decision 23): a full-performance
    /// stage gets its own from [`Limits::full`], once there is a reading of
    /// Linux to work them out from, and has none until then. T0 looks at no
    /// sensor.
    pub const fn limits(&self) -> Option<Limits> {
        match self {
            Self::T1 | Self::T2 | Self::T3 | Self::T4 | Self::T5 => Some(Limits::TARGET),
            Self::T0 | Self::F1 | Self::F2 | Self::F3 | Self::F4 | Self::F5 => None,
        }
    }

    /// A full-performance stage: above the target.
    pub const fn is_full_performance(&self) -> bool {
        matches!(self, Self::F1 | Self::F2 | Self::F3 | Self::F4 | Self::F5)
    }
}

/// Said for every line that names a full-performance stage.
pub const FULL_WAITS: &str = "the full-performance stages wait for a reading of Linux in its 25W \
                              mode on this board, which is not recorded";

/// What a boot has read itself, before a stage that changes something may
/// act in it. A record in the repository says that a stage once passed; this
/// says that the board answers the same way today.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Readings {
    /// The questions of stage T0 were asked in this boot.
    pub asked: bool,
    /// Stage T1's part: the pins are set, the sensor answers, and its first
    /// look is within the limits.
    pub sensor: bool,
    /// The memory's table holds 2133 MHz.
    pub memory_offers_target: bool,
    /// The firmware knows message 83 and its command 2.
    pub memory_floor_known: bool,
    /// This kernel has a floor to send (task 8.6).
    pub memory_floor_chosen: bool,
    /// The CPU's limits and its rate register give the one number to write
    /// and the one to write back.
    pub cpu_number: bool,
    /// The firmware knows message 68.
    pub strap_known: bool,
}

impl Readings {
    /// What [`Readings::sensor`] must be: the sensor measures as it does from
    /// its start, so that every look is a new measurement; the first look
    /// showed both power and temperature; and it was within the limits. A
    /// look that failed is judged "within" by [`Watch`] until a second one
    /// fails, which is right while a rate is held and wrong before one is
    /// raised.
    pub const fn sensor_read(as_started: bool, look: Look, verdict: Verdict) -> bool {
        as_started
            && look.power.is_some()
            && look.millidegrees.is_some()
            && matches!(verdict, Verdict::Within)
    }

    /// Whether this stage may act. The error is for serial; nothing is sent.
    pub const fn permit(&self, stage: Stage) -> Result<(), &'static str> {
        if stage.is_full_performance() {
            return Err(FULL_WAITS);
        }
        if !stage.changes_a_rate() {
            return Ok(());
        }
        if !self.asked {
            return Err("stage T0's questions were not asked in this boot");
        }
        if !self.sensor {
            return Err(
                "the module's power sensor was not read within its limits in this boot, as stage \
                 T1 reads it",
            );
        }
        let (memory, cpu, gpu) = match stage {
            Stage::T2 => (true, false, false),
            Stage::T3 => (false, true, false),
            Stage::T4 => (false, false, true),
            _ => (true, true, true),
        };
        if memory && !self.memory_floor_chosen {
            return Err(
                "no memory request is chosen yet: its client, unit and figure are written down \
                 only after stage T0 ran on the board (task 8.6)",
            );
        }
        if memory && !self.memory_floor_known {
            return Err("the power controller does not know the memory's floor request");
        }
        if memory && !self.memory_offers_target {
            return Err(
                "the memory's table holds no 2133 MHz: the target is not reachable, and no other \
                 rate takes its place",
            );
        }
        if cpu && !self.cpu_number {
            return Err("the CPU's readings give no rate number that may be written");
        }
        if gpu && !self.strap_known {
            return Err("the power controller does not know the strap message");
        }
        Ok(())
    }
}

/// The one line of the stage file: a stage, and for a stage with steps the
/// rate in MHz that it is to end at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    pub stage: Stage,
    pub mhz: Option<u32>,
}

impl Line {
    /// The line that must be recorded as passed on the board before this one
    /// is offered. Stage T4 has three lines, and each needs the one before:
    /// two units at 306 MHz come before any raised clock with two units, 408
    /// MHz before 612 MHz, and all three rates together only after 612 MHz.
    pub const fn before(&self) -> Option<Self> {
        const fn of(stage: Stage, mhz: Option<u32>) -> Option<Line> {
            Some(Line { stage, mhz })
        }
        match (self.stage, self.mhz) {
            (Stage::T4, Some(super::raise::GPC_STEP_MHZ)) => of(Stage::T4, None),
            (Stage::T4, Some(_)) => of(Stage::T4, Some(super::raise::GPC_STEP_MHZ)),
            (Stage::T5, _) => of(Stage::T4, Some(TARGET_GPC_MHZ)),
            (stage, _) => match stage.before() {
                Some(before) => of(before, None),
                None => None,
            },
        }
    }
}

/// Read the stage file. `Ok(None)` for a file without a line: lines that are
/// empty or begin with `#` do not count.
pub fn parse(file: &[u8]) -> Result<Option<Line>, &'static str> {
    if file.len() > MAX_STAGE_FILE {
        return Err("the file is too long");
    }
    let text = core::str::from_utf8(file).map_err(|_| "the file is not text")?;
    let mut found = None;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if found.is_some() {
            return Err("two stages are named, so neither is run");
        }
        let mut words = line.split_ascii_whitespace();
        let name = words.next().unwrap_or("");
        let stage = Stage::ALL
            .into_iter()
            .find(|stage| stage.name() == name)
            .ok_or("the line names no stage")?;
        let mhz = match words.next() {
            None => None,
            Some(number) => Some(
                number
                    .parse::<u32>()
                    .map_err(|_| "the rate is no whole number of MHz")?,
            ),
        };
        if words.next().is_some() {
            return Err("the line has more than a stage and a rate");
        }
        found = Some(Line { stage, mhz });
    }
    Ok(found)
}

/// What an image holds: its stages, and for each the rates in MHz that a
/// line may name. A rate enters a list only with its row in `sources.md`.
#[derive(Debug, Clone, Copy)]
pub struct Image<'a> {
    pub stages: &'a [(Stage, &'a [u32])],
}

impl Image<'_> {
    /// The two stages that read. No list holds a rate, so no line can make
    /// this image ask for one.
    pub const READS: Image<'static> = Image {
        stages: &[(Stage::T0, &[]), (Stage::T1, &[])],
    };

    /// What a kernel for the board holds. A stage gets in here only when its
    /// gate is open, and only together with the list of names in
    /// `arch/aarch64/src/rates.rs` that [`Image::offers_exactly`] is checked
    /// against when a board kernel is built.
    ///
    /// T2, the memory's floor, is in it since 2027-01-01, for a candidate of
    /// visit V3 (owner decision 24 of `orin-llm-speed-v1`). The visit itself
    /// needs the second review and the owner's go (tasks 10.3 and 10.4).
    pub const BOARD: Image<'static> = Image {
        stages: &[(Stage::T0, &[]), (Stage::T1, &[]), (Stage::T2, &[])],
    };

    /// Whether the image holds these stages and no other, in this order, and
    /// no stage has a list of rates.
    pub const fn offers_exactly(&self, stages: &[Stage]) -> bool {
        if self.stages.len() != stages.len() {
            return false;
        }
        let mut i = 0;
        while i < stages.len() {
            let (stage, rates) = self.stages[i];
            if stage as u8 != stages[i] as u8 || !rates.is_empty() {
                return false;
            }
            i += 1;
        }
        true
    }

    /// Whether the image holds this stage.
    pub const fn holds(&self, stage: Stage) -> bool {
        let mut i = 0;
        while i < self.stages.len() {
            if self.stages[i].0 as u8 == stage as u8 {
                return true;
            }
            i += 1;
        }
        false
    }

    /// The target stages as far as they are built. Only the tests and QEMU's
    /// test image hold it: a kernel for the board holds [`Image::BOARD`]
    /// until the loads of the real board are wired to these stages and the
    /// stages before are recorded. Stage T4 has three lines: without a rate
    /// (two units at 306 MHz), to 408 MHz, and to 612 MHz.
    #[cfg(any(test, feature = "rates-stand-in"))]
    pub const TARGET: Image<'static> = Image {
        stages: &[
            (Stage::T0, &[]),
            (Stage::T1, &[]),
            (Stage::T2, &[]),
            (Stage::T3, &[]),
            (Stage::T4, &[408, 612]),
            (Stage::T5, &[]),
        ],
    };
}

/// Whether a line may run. `recorded` says whether the repository records a
/// line as passed on the board. The error is for serial; nothing is sent.
pub fn offer(
    line: Line,
    image: &Image<'_>,
    recorded: impl Fn(Line) -> bool,
) -> Result<Stage, &'static str> {
    if line.mhz == Some(NEVER_GPC_MHZ) {
        return Err("1173 MHz is never asked for");
    }
    if line.stage.is_full_performance() {
        return Err(FULL_WAITS);
    }
    if let Some(mhz) = line.mhz {
        if mhz == NEVER_GPC_MHZ {
            return Err("1173 MHz is never asked for");
        }
        let above = match line.stage {
            Stage::T4 | Stage::T5 | Stage::F2 | Stage::F4 => mhz > TARGET_GPC_MHZ,
            Stage::T2 | Stage::F3 => mhz > TARGET_MEMORY_MHZ,
            Stage::T3 | Stage::F1 | Stage::F5 => mhz > TARGET_CPU_KHZ / 1000,
            Stage::T0 | Stage::T1 => false,
        };
        if above {
            return Err("the rate is above the target, which is what Linux ran at");
        }
    }
    let Some((_, list)) = image.stages.iter().find(|(stage, _)| *stage == line.stage) else {
        return Err("this image does not hold that stage");
    };
    match line.mhz {
        Some(mhz) if !list.contains(&mhz) => return Err("the rate is not on the stage's list"),
        // Stage T4 without a rate is its first part: two units at 306 MHz.
        None if !list.is_empty() && !matches!(line.stage, Stage::T4) => {
            return Err("the stage needs the rate it is to end at")
        }
        _ => {}
    }
    if let Some(before) = line.before() {
        if !recorded(before) {
            return Err("the stage before it is not recorded as passed on the board");
        }
    }
    Ok(line.stage)
}

/// The steps of one stage for one rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan<'a> {
    from: u64,
    steps: &'a [u64],
    seconds: u64,
}

impl<'a> Plan<'a> {
    /// `from` is the rate before the stage, `steps` the rates to go through,
    /// `listed` the image's list for this rate and `target` the highest rate
    /// of the stage. All in Hz. Refused if a step is not listed, is above the
    /// target, or does not lie above the one before.
    pub fn new(
        from: u64,
        steps: &'a [u64],
        listed: &[u64],
        target: u64,
    ) -> Result<Self, &'static str> {
        if steps.is_empty() {
            return Err("the stage has no step");
        }
        let mut below = from;
        for step in steps {
            if *step > target {
                return Err("a step is above the stage's target");
            }
            if !listed.contains(step) {
                return Err("a step is not on the list");
            }
            if *step <= below {
                return Err("a step is not above the one before it");
            }
            below = *step;
        }
        Ok(Self {
            from,
            steps,
            seconds: LOAD_SECONDS,
        })
    }

    /// Test builds only: a shorter load.
    pub const fn with_seconds(mut self, seconds: u64) -> Self {
        self.seconds = seconds;
        self
    }

    pub const fn from(&self) -> u64 {
        self.from
    }
}

/// One rate of the board, as the stage may use it.
pub trait Rate {
    /// The rate that the power controller reports now.
    fn read(&mut self) -> Result<u64, Error>;
    /// What the power controller would give for this rate. Changes nothing.
    fn round(&mut self, hz: u64) -> Result<u64, Error>;
    /// Ask for a rate. The answer is the rate that the request reports.
    fn set(&mut self, hz: u64) -> Result<u64, Error>;
    /// Ask for the rate before the stage.
    fn back(&mut self) -> Result<u64, Error>;
    /// Whether a rate read is the rate without the stage, where `from` is
    /// the rate the plan starts from. One rate, but for the memory, which
    /// the power controller moves by itself while no floor holds it.
    fn is_at_rest(&self, hz: u64, from: u64) -> bool {
        hz == from
    }
    /// The power controller moves this rate by itself, as it does the
    /// memory's. Then one reading shows little: it is read again once a second
    /// while it is held, and given back is only what a later reading shows
    /// below the rate that was held.
    fn moves_by_itself(&self) -> bool {
        false
    }
}

/// The rest of the board.
pub trait Bench {
    fn now(&mut self) -> u64;
    /// Counts of [`Bench::now`] in a second.
    fn frequency(&self) -> u64;
    /// One look at the module's input and at the temperature.
    fn look(&mut self) -> Look;
    /// A piece of steady load, a twentieth of a second at most, so that the
    /// looks between pieces come at least four times a second. The error
    /// names a wrong result.
    fn load(&mut self) -> Result<(), &'static str>;
    /// A short wait without load, a twentieth of a second at most.
    fn rest(&mut self);
    /// Whether the sensor or the chip's buses are in a state in which nothing
    /// may be held or started: asked after each look.
    fn trouble(&mut self) -> Option<&'static str> {
        None
    }
    /// The fan to full speed.
    fn fan_full(&mut self);
    /// Something for serial. Each is printed, word for word.
    fn tell(&mut self, event: Event);
}

/// Why a stage went back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// A row of the limits table, with the look that showed it.
    Limit(Sign, Look),
    /// The power controller refused, or did not answer.
    Refused(Error),
    /// It reports another rate than it promised.
    OtherRate { promised: u64, reported: u64 },
    /// A token or a compared result was wrong.
    WrongResult(&'static str),
    /// See [`Bench::trouble`].
    Trouble(&'static str),
    /// The request for the rate before was not answered, or not held.
    BackNotAnswered,
}

/// What a stage says while it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The rate before the stage, as reported.
    Before(Result<u64, Error>),
    /// The load at the rate before, to compare the first step with.
    Baseline,
    /// "Round rate" for a step, and its answer.
    Rounded(u64, Result<u64, Error>),
    /// The answer is another rate, so the step is not asked for.
    NotAsked(u64),
    /// The load before this step had a look that failed, or no look at all,
    /// so the step is not asked for.
    NotSeen(u64),
    /// A step was asked for, and what the request reported.
    Asked(u64, Result<u64, Error>),
    /// The rate read after it.
    Seen(Result<u64, Error>),
    /// A look, once a second while a rate is raised.
    Looked(Look),
    /// A step's load is over: its highest look, how many looks, and the
    /// longest time between two in milliseconds. The rate is the step's; for one
    /// that moves by itself it is what was read at the end of the load.
    Held(Result<u64, Error>, Option<Power>, u32, u64),
    /// A rate that moves by itself was held until now: the last reading, and
    /// how many there were.
    Kept(u64, u32),
    FallBack(Cause),
    /// The rate before was asked for, and what is read after it.
    Back(Result<u64, Error>),
    /// A later reading, this many milliseconds after the request, is below the
    /// rate that was held: it is given back.
    GivenBack(u64, u64),
    /// No later reading has shown that. With the last one, if there was any.
    NotConfirmed(Option<Result<u64, Error>>),
    Stop(Cause),
    /// No further answer or launch in this boot; the fan is at full speed.
    CutThePower,
}

/// How a stage ended, or stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// Raised to this rate and held there within the limits. The compared
    /// pass and the answer may run; then [`Run::finish`].
    Held(u64),
    /// Not raised: the first step is not offered exactly, or the rate before
    /// is not the one the stage starts from. Nothing was asked for.
    NotRaised,
    /// The rate before was asked for and is read back. Not passed.
    FellBack,
    /// The person must cut the power.
    Stopped,
    /// The rate before is back after a stage that passed.
    Passed(u64),
    /// The stage held its rate and asked for the one before, and no reading
    /// shows that it is back. Not passed.
    NotConfirmed,
}

/// What a boot remembers of its stages.
#[derive(Debug, Default)]
pub struct Boot {
    started: bool,
    no_more_work: bool,
}

impl Boot {
    pub const fn new() -> Self {
        Self {
            started: false,
            no_more_work: false,
        }
    }

    /// Whether an answer or a launch may still start in this boot.
    pub const fn may_work(&self) -> bool {
        !self.no_more_work
    }
}

/// One stage that raises one rate.
pub struct Run<'a> {
    plan: Plan<'a>,
    watch: Watch,
    reached: u64,
    last_look: Option<u64>,
    last_told: Option<u64>,
    /// Of a rate that moves by itself, while it is held.
    last_read: Option<u64>,
    reads: u32,
    over: bool,
}

impl<'a> Run<'a> {
    /// None if a stage was already started in this boot.
    pub fn begin(plan: Plan<'a>, limits: Limits, boot: &mut Boot) -> Option<Self> {
        if boot.started {
            return None;
        }
        boot.started = true;
        Some(Self {
            plan,
            watch: Watch::new(limits),
            reached: plan.from,
            last_look: None,
            last_told: None,
            last_read: None,
            reads: 0,
            over: false,
        })
    }

    /// A further rate of the one stage that sets all three (T5). None unless
    /// that stage has begun in this boot and nothing has gone wrong in it.
    pub fn also(plan: Plan<'a>, limits: Limits, boot: &Boot) -> Option<Self> {
        if !boot.started || boot.no_more_work {
            return None;
        }
        Some(Self {
            plan,
            watch: Watch::new(limits),
            reached: plan.from,
            last_look: None,
            last_told: None,
            last_read: None,
            reads: 0,
            over: false,
        })
    }

    /// The highest look of the step that is held.
    pub fn highest(&self) -> Option<Power> {
        self.watch.highest()
    }

    /// Whether this rate was asked to change and is not yet asked back.
    pub const fn is_raised(&self) -> bool {
        !self.over && self.reached != self.plan.from
    }

    /// Another rate of the same stage fell back or stopped: this one goes
    /// back as well. No further work runs in the boot.
    pub fn abandon<R: Rate, B: Bench>(
        &mut self,
        rate: &mut R,
        bench: &mut B,
        boot: &mut Boot,
    ) -> End {
        if !self.is_raised() {
            self.over = true;
            return End::NotRaised;
        }
        self.over = true;
        boot.no_more_work = true;
        if self.ask_back_now(rate, bench).is_err() {
            return self.stop_now(Cause::BackNotAnswered, bench, boot);
        }
        End::FellBack
    }

    /// Go through the steps.
    pub fn raise<R: Rate, B: Bench>(
        &mut self,
        rate: &mut R,
        bench: &mut B,
        boot: &mut Boot,
    ) -> End {
        if self.over {
            return End::NotRaised;
        }
        let before = rate.read();
        bench.tell(Event::Before(before));
        if !matches!(before, Ok(hz) if rate.is_at_rest(hz, self.plan.from)) {
            self.over = true;
            return End::NotRaised;
        }
        bench.tell(Event::Baseline);
        if let Some(end) = self.hold(self.plan.from, rate, bench, boot) {
            return end;
        }
        for &step in self.plan.steps {
            // A step follows only a load that was looked at, with every look
            // showing power and temperature.
            if !self.watch.step_was_seen() {
                bench.tell(Event::NotSeen(step));
                break;
            }
            let rounded = rate.round(step);
            // A rate that moves by itself has no "round rate": nobody was asked.
            if !rate.moves_by_itself() {
                bench.tell(Event::Rounded(step, rounded));
            }
            match rounded {
                Ok(answer) if answer == step => {}
                Ok(_) => {
                    bench.tell(Event::NotAsked(step));
                    break;
                }
                Err(error) => return self.fall_back(Cause::Refused(error), rate, bench, boot),
            }
            let asked = rate.set(step);
            bench.tell(Event::Asked(step, asked));
            // From here on the rate may have changed, whatever the answer.
            self.reached = step;
            match asked {
                Ok(reported) if reported == step => {}
                Ok(reported) => {
                    let cause = Cause::OtherRate {
                        promised: step,
                        reported,
                    };
                    return self.fall_back(cause, rate, bench, boot);
                }
                Err(error) => return self.fall_back(Cause::Refused(error), rate, bench, boot),
            }
            let seen = rate.read();
            bench.tell(Event::Seen(seen));
            match seen {
                Ok(reported) if reported == step => {}
                Ok(reported) => {
                    let cause = Cause::OtherRate {
                        promised: step,
                        reported,
                    };
                    return self.fall_back(cause, rate, bench, boot);
                }
                Err(error) => return self.fall_back(Cause::Refused(error), rate, bench, boot),
            }
            if let Some(end) = self.hold(step, rate, bench, boot) {
                return end;
            }
        }
        if self.reached == self.plan.from {
            self.over = true;
            return End::NotRaised;
        }
        End::Held(self.reached)
    }

    /// The steady load of one step, with its looks.
    fn hold<R: Rate, B: Bench>(
        &mut self,
        step: u64,
        rate: &mut R,
        bench: &mut B,
        boot: &mut Boot,
    ) -> Option<End> {
        let start = bench.now();
        self.watch.next_step(start);
        self.last_look = None;
        while bench.now().wrapping_sub(start) < self.plan.seconds * bench.frequency() {
            if let Some(end) = self.look_if_due(rate, bench, boot) {
                return Some(end);
            }
            if let Err(wrong) = bench.load() {
                return Some(self.fall_back(Cause::WrongResult(wrong), rate, bench, boot));
            }
        }
        let gap = self.watch.longest_gap() * 1000 / bench.frequency().max(1);
        let read = if rate.moves_by_itself() {
            rate.read()
        } else {
            Ok(step)
        };
        bench.tell(Event::Held(
            read,
            self.watch.highest(),
            self.watch.looks(),
            gap,
        ));
        if self.is_raised() {
            return self.judge_rate(read, rate, bench, boot);
        }
        // The load at the rate before: it may have moved, but not above what a
        // stage starts from.
        if !matches!(read, Ok(hz) if rate.is_at_rest(hz, self.plan.from)) {
            self.over = true;
            return Some(End::NotRaised);
        }
        None
    }

    /// Whether a held rate still reads what was asked for. Any other rate, and
    /// no answer, is a fall back.
    fn judge_rate<R: Rate, B: Bench>(
        &mut self,
        read: Result<u64, Error>,
        rate: &mut R,
        bench: &mut B,
        boot: &mut Boot,
    ) -> Option<End> {
        let cause = match read {
            Ok(hz) if hz == self.reached => {
                // Of another rate nothing was read: the figure is the step's.
                if rate.moves_by_itself() {
                    self.last_read = Some(hz);
                    self.reads = self.reads.saturating_add(1);
                }
                return None;
            }
            Ok(reported) => Cause::OtherRate {
                promised: self.reached,
                reported,
            },
            Err(error) => Cause::Refused(error),
        };
        Some(self.fall_back(cause, rate, bench, boot))
    }

    /// Look if a fifth of a second has passed, and act on it. For the load,
    /// and for the compared pass and the answer between their launches.
    /// `Some` means that the stage is over.
    pub fn look_if_due<R: Rate, B: Bench>(
        &mut self,
        rate: &mut R,
        bench: &mut B,
        boot: &mut Boot,
    ) -> Option<End> {
        if self.over {
            return Some(End::FellBack);
        }
        let now = bench.now();
        let period = bench.frequency() / LOOKS_PER_SECOND;
        if self
            .last_look
            .is_some_and(|last| now.wrapping_sub(last) < period)
        {
            return None;
        }
        self.look_at(now, rate, bench, boot)
    }

    /// One more look, due or not: the last one before the rate before is
    /// asked for, so that no work ends without a look after it. `Some` means
    /// that the stage is over.
    pub fn look_now<R: Rate, B: Bench>(
        &mut self,
        rate: &mut R,
        bench: &mut B,
        boot: &mut Boot,
    ) -> Option<End> {
        if self.over {
            return Some(End::FellBack);
        }
        let now = bench.now();
        self.look_at(now, rate, bench, boot).or_else(|| {
            // The last reading of a held rate, whether due or not.
            (self.is_raised() && rate.moves_by_itself())
                .then(|| rate.read())
                .and_then(|read| self.judge_rate(read, rate, bench, boot))
        })
    }

    /// One look, judged by the limits. True beside it if it was told, which is
    /// once a second. The cause, if there is one, and whether it is a stop.
    fn judge_look<B: Bench>(&mut self, now: u64, bench: &mut B) -> (bool, Option<(Cause, bool)>) {
        self.last_look = Some(now);
        let look = bench.look();
        let told = self
            .last_told
            .is_none_or(|last| now.wrapping_sub(last) >= bench.frequency());
        if told {
            self.last_told = Some(now);
            bench.tell(Event::Looked(look));
        }
        let verdict = self.watch.look(look, now, bench.frequency());
        let cause = match (verdict, bench.trouble()) {
            (Verdict::Stop(sign), _) => Some((Cause::Limit(sign, look), true)),
            // It explains why a look failed, so it is what serial says.
            (_, Some(what)) => Some((Cause::Trouble(what), false)),
            (Verdict::FallBack(sign), None) => Some((Cause::Limit(sign, look), false)),
            (Verdict::Within, None) => None,
        };
        (told, cause)
    }

    fn look_at<R: Rate, B: Bench>(
        &mut self,
        now: u64,
        rate: &mut R,
        bench: &mut B,
        boot: &mut Boot,
    ) -> Option<End> {
        let (told, cause) = self.judge_look(now, bench);
        match cause {
            Some((cause, true)) => Some(self.stop(cause, rate, bench, boot)),
            Some((cause, false)) => Some(self.fall_back(cause, rate, bench, boot)),
            None if told && self.is_raised() && rate.moves_by_itself() => {
                let read = rate.read();
                self.judge_rate(read, rate, bench, boot)
            }
            None => None,
        }
    }

    /// The end of a stage that held its rate: `wrong` names a wrong token or
    /// compared result, if there was one. The rate before is asked for.
    pub fn finish<R: Rate, B: Bench>(
        &mut self,
        wrong: Option<&'static str>,
        rate: &mut R,
        bench: &mut B,
        boot: &mut Boot,
    ) -> End {
        if self.over {
            return End::FellBack;
        }
        if let Some(wrong) = wrong {
            return self.fall_back(Cause::WrongResult(wrong), rate, bench, boot);
        }
        if let Some(last) = self.last_read {
            bench.tell(Event::Kept(last, self.reads));
        }
        self.over = true;
        let asked = bench.now();
        match self.ask_back(rate, bench) {
            Ok(_) if rate.moves_by_itself() => self.confirm_back(asked, rate, bench, boot),
            Ok(hz) => End::Passed(hz),
            Err(()) => self.stop_now(Cause::BackNotAnswered, bench, boot),
        }
    }

    /// After the request for the rate before, for a rate that moves by itself:
    /// read it once a second, with looks, until it is below the one that was
    /// held. The reading right after the request counts for nothing: the rate
    /// may still be on its way, or may still be held.
    fn confirm_back<R: Rate, B: Bench>(
        &mut self,
        asked: u64,
        rate: &mut R,
        bench: &mut B,
        boot: &mut Boot,
    ) -> End {
        let second = bench.frequency();
        let (mut last, mut reads) = (None, 0);
        // Where three rates were raised, another one had the looks until now:
        // the time since this one's own last look says nothing.
        self.watch.next_step(asked);
        while reads < BACK_READS {
            bench.rest();
            let now = bench.now();
            let due = |since: Option<u64>| {
                since.is_none_or(|last| now.wrapping_sub(last) >= second / LOOKS_PER_SECOND)
            };
            if due(self.last_look) {
                match self.judge_look(now, bench).1 {
                    Some((cause, true)) => return self.stop_now(cause, bench, boot),
                    // The rate before was asked for already, and is not asked
                    // for twice.
                    Some((cause, false)) => {
                        boot.no_more_work = true;
                        bench.tell(Event::FallBack(cause));
                        bench.fan_full();
                        bench.tell(Event::NotConfirmed(last));
                        bench.tell(Event::CutThePower);
                        return End::FellBack;
                    }
                    None => {}
                }
            }
            if now.wrapping_sub(asked) < second * u64::from(reads + 1) {
                continue;
            }
            reads += 1;
            let read = rate.read();
            last = Some(read);
            match read {
                // Above what a stage may hold: not at rest.
                Ok(hz) if !rate.is_at_rest(hz, self.plan.from) => {
                    bench.tell(Event::NotConfirmed(last));
                    return self.stop_now(Cause::BackNotAnswered, bench, boot);
                }
                Ok(hz) if hz < self.reached => {
                    let ms = now.wrapping_sub(asked) * 1000 / second.max(1);
                    bench.tell(Event::GivenBack(hz, ms));
                    return End::Passed(hz);
                }
                _ => {}
            }
        }
        bench.tell(Event::NotConfirmed(last));
        End::NotConfirmed
    }

    /// As [`Self::ask_back`], where nobody waits for later readings: the stage
    /// fell back or stopped. It says so if that leaves the question open.
    fn ask_back_now<R: Rate, B: Bench>(&mut self, rate: &mut R, bench: &mut B) -> Result<u64, ()> {
        let result = self.ask_back(rate, bench);
        if rate.moves_by_itself() && self.reached != self.plan.from {
            bench.tell(Event::NotConfirmed(None));
        }
        result
    }

    /// Ask for the rate before and read it. `Err` if it is not there.
    fn ask_back<R: Rate, B: Bench>(&mut self, rate: &mut R, bench: &mut B) -> Result<u64, ()> {
        let seen = rate.back().and_then(|_| rate.read());
        bench.tell(Event::Back(seen));
        match seen {
            Ok(hz) if rate.is_at_rest(hz, self.plan.from) => Ok(hz),
            _ => Err(()),
        }
    }

    fn fall_back<R: Rate, B: Bench>(
        &mut self,
        cause: Cause,
        rate: &mut R,
        bench: &mut B,
        boot: &mut Boot,
    ) -> End {
        self.over = true;
        boot.no_more_work = true;
        bench.tell(Event::FallBack(cause));
        bench.fan_full();
        if self.ask_back_now(rate, bench).is_err() {
            return self.stop_now(Cause::BackNotAnswered, bench, boot);
        }
        bench.tell(Event::CutThePower);
        End::FellBack
    }

    fn stop<R: Rate, B: Bench>(
        &mut self,
        cause: Cause,
        rate: &mut R,
        bench: &mut B,
        boot: &mut Boot,
    ) -> End {
        // Lower is safer, so the rate before is asked for all the same.
        let _ = self.ask_back_now(rate, bench);
        self.stop_now(cause, bench, boot)
    }

    fn stop_now<B: Bench>(&mut self, cause: Cause, bench: &mut B, boot: &mut Boot) -> End {
        self.over = true;
        boot.no_more_work = true;
        bench.tell(Event::Stop(cause));
        bench.fan_full();
        bench.tell(Event::CutThePower);
        End::Stopped
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{vec, vec::Vec};

    const MHZ: u64 = 1_000_000;
    const HZ: u64 = 1000;

    #[test]
    fn the_stage_file_names_one_stage_or_none() {
        let line = |stage, mhz| Ok(Some(Line { stage, mhz }));
        assert_eq!(parse(b""), Ok(None));
        assert_eq!(parse(b"# nothing today\n\n   \r\n"), Ok(None));
        assert_eq!(parse(b"t0\n"), line(Stage::T0, None));
        assert_eq!(parse(b"# visit V1\r\n  t0  \r\n"), line(Stage::T0, None));
        assert_eq!(parse(b"t4 408"), line(Stage::T4, Some(408)));
        assert_eq!(parse(b"f2\t408\n"), line(Stage::F2, Some(408)));
        assert_eq!(
            parse(b"t2\nt3\n"),
            Err("two stages are named, so neither is run")
        );
        assert_eq!(
            parse(b"t0\nt0\n"),
            Err("two stages are named, so neither is run")
        );
        assert_eq!(parse(b"T0"), Err("the line names no stage"));
        assert_eq!(parse(b"r5"), Err("the line names no stage"));
        assert_eq!(parse(b"10"), Err("the line names no stage"));
        assert_eq!(
            parse(b"t4 612.5"),
            Err("the rate is no whole number of MHz")
        );
        assert_eq!(parse(b"t4 -1"), Err("the rate is no whole number of MHz"));
        assert_eq!(
            parse(b"t4 408 612"),
            Err("the line has more than a stage and a rate")
        );
        assert_eq!(parse(&[0xFF, b't', b'0']), Err("the file is not text"));
        assert_eq!(parse(&[b'#'; 257]), Err("the file is too long"));
    }

    #[test]
    fn this_image_offers_the_two_stages_that_read_and_no_rate() {
        let all = |_| true;
        let none = |_| false;
        let line = |text: &[u8]| parse(text).unwrap().unwrap();
        assert_eq!(offer(line(b"t0"), &Image::READS, none), Ok(Stage::T0));
        assert_eq!(offer(line(b"t1"), &Image::READS, all), Ok(Stage::T1));
        // The stage before must be recorded.
        assert_eq!(
            offer(line(b"t1"), &Image::READS, none),
            Err("the stage before it is not recorded as passed on the board")
        );
        // With the one record there is, T0's: the two that read, and nothing
        // that changes a rate.
        let t0 = |line: Line| line.stage == Stage::T0 && line.mhz.is_none();
        for stage in Stage::ALL {
            let offered = offer(Line { stage, mhz: None }, &Image::READS, t0);
            assert_eq!(offered.is_ok(), !stage.changes_a_rate(), "{stage:?}");
        }
        // Every stage that changes a rate, with every record there is.
        for stage in Stage::ALL {
            let offered = offer(Line { stage, mhz: None }, &Image::READS, all);
            assert_eq!(offered.is_ok(), !stage.changes_a_rate(), "{stage:?}");
            // And no line with a rate, whatever the rate.
            for mhz in [
                0, 204, 306, 408, 510, 612, 613, 918, 1173, 1420, 1497, 2133, 3199,
            ] {
                let line = Line {
                    stage,
                    mhz: Some(mhz),
                };
                assert!(offer(line, &Image::READS, all).is_err(), "{stage:?} {mhz}");
            }
        }
    }

    /// An image as later tasks may build it, to show the order of the checks.
    #[test]
    fn a_rate_is_offered_only_from_the_list_and_never_above_the_target() {
        let image = Image {
            stages: &[
                (Stage::T2, &[2133, 3199]),
                (Stage::T3, &[]),
                (Stage::T4, &[306, 408, 612, 918, 1173]),
            ],
        };
        let all = |_| true;
        let ask = |stage, mhz| offer(Line { stage, mhz }, &image, all);
        assert_eq!(ask(Stage::T4, Some(408)), Ok(Stage::T4));
        assert_eq!(ask(Stage::T4, Some(612)), Ok(Stage::T4));
        // Above the target, even though this made-up list holds them.
        assert_eq!(
            ask(Stage::T4, Some(918)),
            Err("the rate is above the target, which is what Linux ran at")
        );
        assert_eq!(
            ask(Stage::T2, Some(3199)),
            Err("the rate is above the target, which is what Linux ran at")
        );
        assert_eq!(
            ask(Stage::T4, Some(1173)),
            Err("1173 MHz is never asked for")
        );
        assert_eq!(
            ask(Stage::T4, Some(510)),
            Err("the rate is not on the stage's list")
        );
        // Stage T4 without a rate is its first part: two units, no clock.
        assert_eq!(ask(Stage::T4, None), Ok(Stage::T4));
        assert_eq!(
            ask(Stage::T2, None),
            Err("the stage needs the rate it is to end at")
        );
        assert_eq!(ask(Stage::T2, Some(2133)), Ok(Stage::T2));
        assert_eq!(
            ask(Stage::T5, None),
            Err("this image does not hold that stage")
        );
        // The stage before, by the record.
        let only_t1 = |line: Line| line.stage == Stage::T1;
        let line = Line {
            stage: Stage::T3,
            mhz: None,
        };
        assert!(offer(line, &image, only_t1).is_err());
        let line = Line {
            stage: Stage::T2,
            mhz: Some(2133),
        };
        assert_eq!(offer(line, &image, only_t1), Ok(Stage::T2));
    }

    /// The lines of the target stages, and no line of a stage above them:
    /// whatever an image holds, and whatever the repository records.
    #[test]
    fn the_target_image_takes_its_lines_and_no_full_performance_line() {
        let all = |_| true;
        let ask = |text: &[u8]| offer(parse(text).unwrap().unwrap(), &Image::TARGET, all);
        for (text, stage) in [
            (&b"t2"[..], Stage::T2),
            (b"t3", Stage::T3),
            (b"t4", Stage::T4),
            (b"t4 408", Stage::T4),
            (b"t4 612", Stage::T4),
            (b"t5", Stage::T5),
        ] {
            assert_eq!(ask(text), Ok(stage));
        }
        for text in [&b"t4 510"[..], b"t4 306", b"t2 2133", b"t3 1420", b"t5 612"] {
            assert_eq!(ask(text), Err("the rate is not on the stage's list"));
        }
        for text in [&b"t4 613"[..], b"t4 918", b"t5 918", b"t2 3199", b"t3 1497"] {
            assert_eq!(
                ask(text),
                Err("the rate is above the target, which is what Linux ran at")
            );
        }
        assert_eq!(ask(b"t4 1173"), Err("1173 MHz is never asked for"));
        // An image that held every stage with every rate would still refuse.
        let everything: [(Stage, &[u32]); 11] =
            Stage::ALL.map(|stage| (stage, &[408, 612, 918, 1173, 1420, 1497, 2133, 3199][..]));
        let image = Image {
            stages: &everything,
        };
        for stage in Stage::ALL.into_iter().filter(Stage::is_full_performance) {
            for mhz in [
                None,
                Some(408),
                Some(612),
                Some(918),
                Some(1497),
                Some(3199),
            ] {
                assert_eq!(offer(Line { stage, mhz }, &image, all), Err(FULL_WAITS));
                assert_eq!(
                    offer(Line { stage, mhz }, &Image::TARGET, all),
                    Err(FULL_WAITS)
                );
            }
        }
        // And the order: each needs the one before it in the record.
        for (stage, before) in [
            (Stage::T2, Stage::T1),
            (Stage::T3, Stage::T2),
            (Stage::T4, Stage::T3),
            (Stage::T5, Stage::T4),
        ] {
            let line = Line { stage, mhz: None };
            assert_eq!(
                offer(line, &Image::TARGET, |recorded| recorded.stage != before),
                Err("the stage before it is not recorded as passed on the board")
            );
        }
    }

    /// "First run with fewer units: the GPU's clock is 306 MHz." So a line
    /// of stage T4 that raises the clock needs the record of the line before
    /// it: `t4` before `t4 408`, and `t4 408` before `t4 612`.
    #[test]
    fn a_line_with_a_rate_needs_the_line_before_it_on_record() {
        let ask = |text: &[u8], recorded: &[&[u8]]| {
            let line = |text: &[u8]| parse(text).unwrap().unwrap();
            offer(line(text), &Image::TARGET, |before| {
                recorded.iter().any(|r| line(r) == before)
            })
        };
        const NOT: Result<Stage, &str> =
            Err("the stage before it is not recorded as passed on the board");
        let to_t3: [&[u8]; 4] = [b"t0", b"t1", b"t2", b"t3"];
        assert_eq!(ask(b"t4", &to_t3), Ok(Stage::T4));
        assert_eq!(ask(b"t4 408", &to_t3), NOT);
        assert_eq!(ask(b"t4 612", &to_t3), NOT);
        let two_units: [&[u8]; 5] = [b"t0", b"t1", b"t2", b"t3", b"t4"];
        assert_eq!(ask(b"t4 408", &two_units), Ok(Stage::T4));
        assert_eq!(ask(b"t4 612", &two_units), NOT);
        assert_eq!(ask(b"t5", &two_units), NOT);
        let at_408: [&[u8]; 6] = [b"t0", b"t1", b"t2", b"t3", b"t4", b"t4 408"];
        assert_eq!(ask(b"t4 612", &at_408), Ok(Stage::T4));
        assert_eq!(ask(b"t5", &at_408), NOT);
        let at_612: [&[u8]; 7] = [b"t0", b"t1", b"t2", b"t3", b"t4", b"t4 408", b"t4 612"];
        assert_eq!(ask(b"t5", &at_612), Ok(Stage::T5));
    }

    #[test]
    fn a_stage_acts_only_on_what_the_boot_has_read_itself() {
        let all = Readings {
            asked: true,
            sensor: true,
            memory_offers_target: true,
            memory_floor_known: true,
            memory_floor_chosen: true,
            cpu_number: true,
            strap_known: true,
        };
        for stage in Stage::ALL {
            assert_eq!(
                all.permit(stage).is_ok(),
                !stage.is_full_performance(),
                "{stage:?}"
            );
            assert_eq!(
                Readings::default().permit(stage).is_ok(),
                !stage.changes_a_rate(),
                "{stage:?}"
            );
        }
        // Each reading, and the stages that cannot do without it.
        type Lose = fn(&mut Readings);
        let cases: [(Lose, &[Stage]); 7] = [
            (
                |r| r.asked = false,
                &[Stage::T2, Stage::T3, Stage::T4, Stage::T5],
            ),
            (
                |r| r.sensor = false,
                &[Stage::T2, Stage::T3, Stage::T4, Stage::T5],
            ),
            (|r| r.memory_offers_target = false, &[Stage::T2, Stage::T5]),
            (|r| r.memory_floor_known = false, &[Stage::T2, Stage::T5]),
            (|r| r.memory_floor_chosen = false, &[Stage::T2, Stage::T5]),
            (|r| r.cpu_number = false, &[Stage::T3, Stage::T5]),
            (|r| r.strap_known = false, &[Stage::T4, Stage::T5]),
        ];
        for (lose, refused) in cases {
            let mut readings = all;
            lose(&mut readings);
            for stage in [
                Stage::T0,
                Stage::T1,
                Stage::T2,
                Stage::T3,
                Stage::T4,
                Stage::T5,
            ] {
                assert_eq!(
                    readings.permit(stage).is_err(),
                    refused.contains(&stage),
                    "{stage:?} {readings:?}"
                );
            }
        }
    }

    #[test]
    fn a_plan_holds_only_listed_steps_up_to_its_target() {
        let listed = [408 * MHZ, 612 * MHZ, 918 * MHZ];
        let plan = |steps: &'static [u64], target| Plan::new(306 * MHZ, steps, &listed, target);
        assert!(plan(&[408 * MHZ, 612 * MHZ], 612 * MHZ).is_ok());
        assert_eq!(plan(&[], 612 * MHZ), Err("the stage has no step"));
        assert_eq!(
            plan(&[408 * MHZ, 918 * MHZ], 612 * MHZ),
            Err("a step is above the stage's target")
        );
        assert_eq!(
            plan(&[408 * MHZ, 612 * MHZ], 408 * MHZ),
            Err("a step is above the stage's target")
        );
        assert_eq!(
            plan(&[510 * MHZ], 612 * MHZ),
            Err("a step is not on the list")
        );
        assert_eq!(
            plan(&[612 * MHZ, 408 * MHZ], 612 * MHZ),
            Err("a step is not above the one before it")
        );
        assert_eq!(
            Plan::new(408 * MHZ, &[408 * MHZ], &listed, 612 * MHZ),
            Err("a step is not above the one before it")
        );
    }

    /// A power controller with one clock.
    struct Clock {
        hz: u64,
        offered: Vec<u64>,
        /// Refuse "round rate" or "set rate" with this error.
        refuse_round: Option<Error>,
        refuse_set: Option<Error>,
        /// The request reports the step, and the clock then reads this.
        reads_other: Option<u64>,
        /// The request itself reports this.
        reports_other: Option<u64>,
        /// The rate before is not given back.
        back_fails: bool,
        log: Vec<(&'static str, u64)>,
    }

    impl Clock {
        fn new() -> Self {
            Self {
                hz: 306 * MHZ,
                offered: vec![306 * MHZ, 408 * MHZ, 612 * MHZ, 918 * MHZ],
                refuse_round: None,
                refuse_set: None,
                reads_other: None,
                reports_other: None,
                back_fails: false,
                log: Vec::new(),
            }
        }
        fn sets(&self) -> Vec<u64> {
            let asked = |(what, hz): &(&str, u64)| (*what != "round").then_some(*hz);
            self.log.iter().filter_map(asked).collect()
        }
    }

    impl Rate for Clock {
        fn read(&mut self) -> Result<u64, Error> {
            Ok(self.hz)
        }
        fn round(&mut self, hz: u64) -> Result<u64, Error> {
            self.log.push(("round", hz));
            if let Some(error) = self.refuse_round {
                return Err(error);
            }
            // The next rate that is offered, as the real one rounds up.
            Ok(*self.offered.iter().find(|o| **o >= hz).unwrap_or(&hz))
        }
        fn set(&mut self, hz: u64) -> Result<u64, Error> {
            self.log.push(("set", hz));
            if let Some(error) = self.refuse_set {
                return Err(error);
            }
            self.hz = self.reads_other.unwrap_or(hz);
            Ok(self.reports_other.unwrap_or(hz))
        }
        fn back(&mut self) -> Result<u64, Error> {
            self.log.push(("back", 306 * MHZ));
            if self.back_fails {
                return Err(Error::Timeout);
            }
            self.hz = 306 * MHZ;
            Ok(self.hz)
        }
    }

    /// Looks by a script. Phase 1 is the load at the rate before, phase 2 the
    /// first step, phase 3 the second.
    struct Table {
        time: u64,
        phase: usize,
        /// Looks and load pieces in this phase so far.
        looked: usize,
        loads: usize,
        /// In this phase, the look with this number is this one.
        script: Vec<(usize, usize, Look)>,
        /// Every look is this one.
        always: Option<Look>,
        /// A wrong result, or 600 ms, in this piece of this phase.
        wrong_at: Option<(usize, usize)>,
        slow_at: Option<(usize, usize)>,
        /// Trouble from this look of this phase on.
        trouble_at: Option<(usize, usize)>,
        fan: u32,
        events: Vec<Event>,
    }

    fn good() -> Look {
        look(5_000, 1_000, 40_000)
    }

    fn look(millivolts: u32, milliamps: u32, millidegrees: i32) -> Look {
        Look {
            power: Some(Power {
                millivolts,
                milliamps,
            }),
            millidegrees: Some(millidegrees),
        }
    }

    impl Table {
        fn new() -> Self {
            Self {
                time: 0,
                phase: 0,
                looked: 0,
                loads: 0,
                script: Vec::new(),
                always: None,
                wrong_at: None,
                slow_at: None,
                trouble_at: None,
                fan: 0,
                events: Vec::new(),
            }
        }
        /// Good looks, and this one as look `nth` of the first step.
        fn then(nth: usize, bad: Look) -> Self {
            let mut table = Self::new();
            table.script.push((2, nth, bad));
            table
        }
        fn has(&self, wanted: impl Fn(&Event) -> bool) -> bool {
            self.events.iter().any(wanted)
        }
    }

    impl Bench for Table {
        fn now(&mut self) -> u64 {
            self.time += 1;
            self.time
        }
        fn frequency(&self) -> u64 {
            HZ
        }
        fn look(&mut self) -> Look {
            let here = (self.phase, self.looked);
            self.looked += 1;
            let scripted = self.script.iter().find(|(p, n, _)| (*p, *n) == here);
            self.always.or(scripted.map(|s| s.2)).unwrap_or(good())
        }
        fn load(&mut self) -> Result<(), &'static str> {
            let here = Some((self.phase, self.loads));
            self.loads += 1;
            self.time += if self.slow_at == here { 600 } else { 40 };
            if self.wrong_at == here {
                return Err("a result of the load is wrong");
            }
            Ok(())
        }
        fn rest(&mut self) {
            self.time += 40;
        }
        fn trouble(&mut self) -> Option<&'static str> {
            (self
                .trouble_at
                .is_some_and(|(p, n)| self.phase == p && self.looked > n))
            .then_some("trouble, as the test asked")
        }
        fn fan_full(&mut self) {
            self.fan += 1;
        }
        fn tell(&mut self, event: Event) {
            if matches!(event, Event::Baseline | Event::Asked(..)) {
                self.phase += 1;
                self.looked = 0;
                self.loads = 0;
            }
            self.events.push(event);
        }
    }

    const STEPS: [u64; 2] = [408 * MHZ, 612 * MHZ];

    fn plan() -> Plan<'static> {
        Plan::new(306 * MHZ, &STEPS, &STEPS, 612 * MHZ).unwrap()
    }

    fn go(clock: &mut Clock, table: &mut Table) -> (End, Boot) {
        let mut boot = Boot::new();
        let mut run = Run::begin(plan(), Limits::TARGET, &mut boot).unwrap();
        (run.raise(clock, table, &mut boot), boot)
    }

    #[test]
    fn a_rate_rises_step_by_step_with_a_load_and_looks_after_each() {
        let (mut clock, mut table) = (Clock::new(), Table::new());
        let mut boot = Boot::new();
        let mut run = Run::begin(plan(), Limits::TARGET, &mut boot).unwrap();
        assert_eq!(
            run.raise(&mut clock, &mut table, &mut boot),
            End::Held(612 * MHZ)
        );
        assert_eq!(
            clock.log,
            [
                ("round", 408 * MHZ),
                ("set", 408 * MHZ),
                ("round", 612 * MHZ),
                ("set", 612 * MHZ)
            ]
        );
        assert!(boot.may_work() && table.fan == 0);
        // The baseline and two steps: 10 s each, a look at least four times a
        // second, told once a second.
        let held: Vec<_> = table
            .events
            .iter()
            .filter_map(|event| match event {
                Event::Held(step, highest, looks, gap) => {
                    Some((step.unwrap(), *highest, *looks, *gap))
                }
                _ => None,
            })
            .collect();
        assert_eq!(held.len(), 3);
        for ((step, highest, looks, gap), wanted) in held.iter().zip([306, 408, 612]) {
            assert_eq!(*step, wanted * MHZ);
            assert_eq!(highest.unwrap().milliwatts(), 5_000);
            assert!(*looks >= 40 && *gap < 250, "{looks} looks, {gap} ms");
        }
        let told = table
            .events
            .iter()
            .filter(|e| matches!(e, Event::Looked(_)));
        assert!((28..=33).contains(&told.count()));
        // A look between launches of the answer, then the end: the rate
        // before is asked for and seen.
        assert_eq!(run.look_if_due(&mut clock, &mut table, &mut boot), None);
        assert_eq!(
            run.finish(None, &mut clock, &mut table, &mut boot),
            End::Passed(306 * MHZ)
        );
        assert_eq!(clock.hz, 306 * MHZ);
        assert_eq!(table.events.last(), Some(&Event::Back(Ok(306 * MHZ))));
        assert!(boot.may_work());
        // Not twice in one boot.
        assert!(Run::begin(plan(), Limits::TARGET, &mut boot).is_none());
    }

    /// The figures of owner decision 23, and who gets them.
    #[test]
    fn only_t1_to_t5_have_the_target_stages_limits() {
        use Stage::*;
        for stage in Stage::ALL {
            let limits = stage.limits();
            if matches!(stage, T1 | T2 | T3 | T4 | T5) {
                let limits = limits.unwrap();
                assert_eq!((limits.milliwatts, limits.milliamps), (16_000, 3_200));
                assert_eq!(limits.rise_milliwatts, 3_000);
                assert_eq!((limits.millivolts, limits.millidegrees), (4_750, 70_000));
            } else {
                assert_eq!(limits, None, "{}", stage.name());
            }
        }
    }

    /// Each row of the fall-back table: the old rate is asked for again and
    /// read back, the fan is told, and nothing more runs in the boot.
    #[test]
    fn every_row_of_the_table_asks_for_the_rate_before() {
        use Sign::*;
        let rows = [
            (look(5_001, 3_200, 40_000), Power),
            (look(4_800, 3_201, 40_000), Current),
            (look(5_000, 1_601, 40_000), Rise),
            (look(4_749, 1_000, 40_000), Voltage),
            (look(5_000, 1_000, 70_000), Heat),
        ];
        for (bad, sign) in rows {
            let (mut clock, mut table) = (Clock::new(), Table::then(7, bad));
            let (end, boot) = go(&mut clock, &mut table);
            assert_eq!(end, End::FellBack, "{sign:?}");
            assert_eq!(clock.sets(), [408 * MHZ, 306 * MHZ], "{sign:?}");
            assert_eq!(clock.hz, 306 * MHZ);
            assert!(!boot.may_work() && table.fan == 1);
            assert!(table.has(|e| *e == Event::FallBack(Cause::Limit(sign, bad))));
            let n = table.events.len();
            assert_eq!(
                table.events[n - 2..],
                [Event::Back(Ok(306 * MHZ)), Event::CutThePower]
            );
        }
        // The value just within a row goes on to the last step. (For power
        // and current the rise would come first here; their edges are in
        // `power.rs`.)
        for within in [
            look(5_000, 1_600, 40_000),
            look(4_750, 1_000, 40_000),
            look(5_000, 1_000, 69_999),
        ] {
            let (mut clock, mut table) = (Clock::new(), Table::then(7, within));
            let (end, boot) = go(&mut clock, &mut table);
            assert_eq!(end, End::Held(612 * MHZ), "{within:?}");
            assert!(boot.may_work());
        }
    }

    #[test]
    fn the_sensor_lost_for_two_looks_falls_back_and_one_look_does_not() {
        let blind = Look {
            power: None,
            millidegrees: Some(40_000),
        };
        let (mut clock, mut table) = (Clock::new(), Table::new());
        table.script = vec![(2, 7, blind), (2, 9, blind), (2, 10, blind)];
        let (end, boot) = go(&mut clock, &mut table);
        assert_eq!(end, End::FellBack);
        assert_eq!((table.phase, table.looked), (2, 11));
        assert!(table.has(|e| *e == Event::FallBack(Cause::Limit(Sign::Sensor, blind))));
        assert_eq!(clock.sets(), [408 * MHZ, 306 * MHZ]);
        assert!(!boot.may_work());
        // A look that comes too late counts the same.
        let (mut clock, mut table) = (Clock::new(), Table::new());
        table.slow_at = Some((2, 30));
        let (end, _) = go(&mut clock, &mut table);
        assert_eq!(end, End::FellBack);
        assert!(table.has(|e| matches!(e, Event::FallBack(Cause::Limit(Sign::Late { .. }, _)))));
    }

    /// "Next step: when a step's 10 seconds of load end with every look
    /// within the limits." A look that failed is unknown, not within.
    #[test]
    fn no_step_follows_a_load_in_which_a_look_failed() {
        let blind = Look {
            power: None,
            millidegrees: Some(40_000),
        };
        // Every other look of the load at the rate before fails: never two
        // in a row, so it is no fall back. But half the load went unseen.
        let (mut clock, mut table) = (Clock::new(), Table::new());
        table.script = (0..200).step_by(2).map(|n| (1, n, blind)).collect();
        let (end, boot) = go(&mut clock, &mut table);
        assert_eq!(
            clock.sets(),
            Vec::<u64>::new(),
            "asked after a half-blind load"
        );
        assert_eq!(end, End::NotRaised);
        assert!(boot.may_work());
        // The same in the first step: it is held, the second is not asked for.
        let (mut clock, mut table) = (Clock::new(), Table::new());
        table.script = vec![(2, 20, blind)];
        let (end, _) = go(&mut clock, &mut table);
        assert_eq!(clock.sets(), [408 * MHZ]);
        assert_eq!(end, End::Held(408 * MHZ));
        assert!(table.has(|e| *e == Event::NotSeen(612 * MHZ)));
    }

    /// Before a rate is raised, "the sensor was read" means a reading.
    #[test]
    fn a_first_look_that_failed_is_no_reading_of_the_sensor() {
        let blind = Look {
            power: None,
            millidegrees: Some(40_000),
        };
        let no_heat = Look {
            millidegrees: None,
            ..good()
        };
        let judge = |look| Watch::new(Limits::TARGET).look(look, 0, HZ);
        // The watch calls one failed look "within": it waits for the second.
        assert_eq!(judge(blind), Verdict::Within);
        assert!(!Readings::sensor_read(true, blind, judge(blind)));
        assert!(!Readings::sensor_read(true, no_heat, judge(no_heat)));
        assert!(Readings::sensor_read(true, good(), judge(good())));
        // A sensor that was set up otherwise may hand out old values.
        assert!(!Readings::sensor_read(false, good(), judge(good())));
        let hot = look(5_000, 1_000, 70_000);
        assert!(!Readings::sensor_read(true, hot, judge(hot)));
    }

    /// A counter that gives no time gives no load and no look: nothing may be
    /// asked for then.
    #[test]
    fn a_clock_without_a_rate_raises_nothing() {
        struct Still(Table);
        impl Bench for Still {
            fn now(&mut self) -> u64 {
                self.0.now()
            }
            fn frequency(&self) -> u64 {
                0
            }
            fn look(&mut self) -> Look {
                self.0.look()
            }
            fn load(&mut self) -> Result<(), &'static str> {
                self.0.load()
            }
            fn rest(&mut self) {
                self.0.rest()
            }
            fn fan_full(&mut self) {
                self.0.fan_full()
            }
            fn tell(&mut self, event: Event) {
                self.0.tell(event)
            }
        }
        let (mut clock, mut table) = (Clock::new(), Still(Table::new()));
        let mut boot = Boot::new();
        let mut run = Run::begin(plan(), Limits::TARGET, &mut boot).unwrap();
        let end = run.raise(&mut clock, &mut table, &mut boot);
        assert_eq!(clock.sets(), Vec::<u64>::new(), "asked without one look");
        assert_eq!(end, End::NotRaised);
    }

    #[test]
    fn the_modules_own_limits_stop_and_call_the_person() {
        for (bad, sign) in [
            (look(5_000, 5_000, 40_000), Sign::Power),
            (look(4_000, 4_800, 40_000), Sign::Current),
            (look(5_000, 1_000, 85_000), Sign::Heat),
        ] {
            let (mut clock, mut table) = (Clock::new(), Table::then(3, bad));
            let (end, boot) = go(&mut clock, &mut table);
            assert_eq!(end, End::Stopped);
            // The rate before is asked for all the same.
            assert_eq!(clock.sets(), [408 * MHZ, 306 * MHZ]);
            assert!(!boot.may_work() && table.fan == 1);
            let n = table.events.len();
            assert_eq!(
                table.events[n - 3..],
                [
                    Event::Back(Ok(306 * MHZ)),
                    Event::Stop(Cause::Limit(sign, bad)),
                    Event::CutThePower
                ]
            );
        }
    }

    #[test]
    fn a_load_above_the_limits_before_any_step_raises_nothing() {
        let (mut clock, mut table) = (Clock::new(), Table::new());
        table.always = Some(look(5_000, 3_300, 40_000));
        let (end, boot) = go(&mut clock, &mut table);
        assert_eq!(end, End::FellBack);
        assert!(!clock
            .log
            .iter()
            .any(|(what, _)| *what == "set" || *what == "round"));
        assert!(!boot.may_work());
    }

    #[test]
    fn a_rounding_answer_above_the_step_means_the_step_is_not_asked_for() {
        // 408 MHz is not offered: "round rate" answers 612 MHz.
        let (mut clock, mut table) = (Clock::new(), Table::new());
        clock.offered = vec![306 * MHZ, 612 * MHZ];
        let (end, boot) = go(&mut clock, &mut table);
        assert_eq!(end, End::NotRaised);
        assert_eq!(clock.log, [("round", 408 * MHZ)]);
        assert!(table.has(|e| *e == Event::NotAsked(408 * MHZ)));
        assert!(boot.may_work() && table.fan == 0);
        // 612 MHz is not offered: the stage ends at 408 MHz, and is told so.
        let (mut clock, mut table) = (Clock::new(), Table::new());
        clock.offered = vec![306 * MHZ, 408 * MHZ, 918 * MHZ];
        let (end, _) = go(&mut clock, &mut table);
        assert_eq!(end, End::Held(408 * MHZ));
        assert_eq!(clock.sets(), [408 * MHZ]);
        assert!(table.has(|e| *e == Event::Rounded(612 * MHZ, Ok(918 * MHZ))));
    }

    #[test]
    fn a_refusal_ends_the_stage_and_is_not_asked_twice() {
        let refused = Error::Refused(-22);
        // "Round rate" refused: nothing was set, the rate before is asked for.
        let (mut clock, mut table) = (Clock::new(), Table::new());
        clock.refuse_round = Some(refused);
        let (end, boot) = go(&mut clock, &mut table);
        assert_eq!(end, End::FellBack);
        assert_eq!(clock.log, [("round", 408 * MHZ), ("back", 306 * MHZ)]);
        assert!(!boot.may_work());
        // "Set rate" refused, and one that gets no answer.
        for error in [refused, Error::Timeout] {
            let (mut clock, mut table) = (Clock::new(), Table::new());
            clock.refuse_set = Some(error);
            let (end, _) = go(&mut clock, &mut table);
            assert_eq!(end, End::FellBack);
            assert_eq!(clock.sets(), [408 * MHZ, 306 * MHZ]);
            assert!(table.has(|e| *e == Event::FallBack(Cause::Refused(error))));
        }
    }

    #[test]
    fn a_rate_that_was_not_promised_falls_back() {
        // The request reports another rate than "round rate" promised.
        let (mut clock, mut table) = (Clock::new(), Table::new());
        clock.reports_other = Some(510 * MHZ);
        let (end, _) = go(&mut clock, &mut table);
        assert_eq!(end, End::FellBack);
        let cause = Cause::OtherRate {
            promised: 408 * MHZ,
            reported: 510 * MHZ,
        };
        assert!(table.has(|e| *e == Event::FallBack(cause)));
        assert_eq!(clock.sets(), [408 * MHZ, 306 * MHZ]);
        // The request reports the step, and the clock then reads another.
        let (mut clock, mut table) = (Clock::new(), Table::new());
        clock.reads_other = Some(918 * MHZ);
        let (end, boot) = go(&mut clock, &mut table);
        assert_eq!(end, End::FellBack);
        let cause = Cause::OtherRate {
            promised: 408 * MHZ,
            reported: 918 * MHZ,
        };
        assert!(table.has(|e| *e == Event::FallBack(cause)));
        assert_eq!(clock.hz, 306 * MHZ);
        assert!(!boot.may_work());
    }

    #[test]
    fn a_fall_back_that_gets_no_answer_stops_and_calls_the_person() {
        let (mut clock, mut table) = (Clock::new(), Table::then(7, look(5_000, 1_000, 71_000)));
        clock.back_fails = true;
        let (end, boot) = go(&mut clock, &mut table);
        assert_eq!(end, End::Stopped);
        assert!(!boot.may_work() && table.fan == 2);
        let n = table.events.len();
        assert_eq!(
            table.events[n - 3..],
            [
                Event::Back(Err(Error::Timeout)),
                Event::Stop(Cause::BackNotAnswered),
                Event::CutThePower
            ]
        );
        // Also at the end of a stage that held.
        let (mut clock, mut table) = (Clock::new(), Table::new());
        let mut boot = Boot::new();
        let mut run = Run::begin(plan(), Limits::TARGET, &mut boot).unwrap();
        run.raise(&mut clock, &mut table, &mut boot);
        clock.back_fails = true;
        assert_eq!(
            run.finish(None, &mut clock, &mut table, &mut boot),
            End::Stopped
        );
        assert!(!boot.may_work());
    }

    #[test]
    fn a_wrong_result_falls_back_in_the_load_and_after_it() {
        let (mut clock, mut table) = (Clock::new(), Table::new());
        table.wrong_at = Some((2, 30));
        let (end, boot) = go(&mut clock, &mut table);
        assert_eq!(end, End::FellBack);
        assert!(!boot.may_work());
        assert_eq!(clock.sets(), [408 * MHZ, 306 * MHZ]);
        // In the compared pass or the answer, at the raised rate.
        let (mut clock, mut table) = (Clock::new(), Table::new());
        let mut boot = Boot::new();
        let mut run = Run::begin(plan(), Limits::TARGET, &mut boot).unwrap();
        assert_eq!(
            run.raise(&mut clock, &mut table, &mut boot),
            End::Held(612 * MHZ)
        );
        let end = run.finish(Some("token 3 is wrong"), &mut clock, &mut table, &mut boot);
        assert_eq!(end, End::FellBack);
        assert!(table.has(|e| *e == Event::FallBack(Cause::WrongResult("token 3 is wrong"))));
        assert_eq!(clock.hz, 306 * MHZ);
        assert!(!boot.may_work());
        // Nothing more happens in a stage that is over.
        let before = clock.log.len();
        assert_eq!(run.raise(&mut clock, &mut table, &mut boot), End::NotRaised);
        assert_eq!(
            run.finish(None, &mut clock, &mut table, &mut boot),
            End::FellBack
        );
        assert_eq!(clock.log.len(), before);
    }

    #[test]
    fn a_look_during_the_answer_falls_back_too() {
        let (mut clock, mut table) = (Clock::new(), Table::new());
        let mut boot = Boot::new();
        let mut run = Run::begin(plan(), Limits::TARGET, &mut boot).unwrap();
        assert_eq!(
            run.raise(&mut clock, &mut table, &mut boot),
            End::Held(612 * MHZ)
        );
        table.always = Some(look(4_700, 1_000, 40_000));
        table.time += 200;
        assert_eq!(
            run.look_if_due(&mut clock, &mut table, &mut boot),
            Some(End::FellBack)
        );
        assert_eq!(clock.hz, 306 * MHZ);
        assert!(!boot.may_work());
    }

    #[test]
    fn the_last_look_before_the_rate_goes_back_is_taken_whether_due_or_not() {
        let (mut clock, mut table) = (Clock::new(), Table::new());
        let mut boot = Boot::new();
        let mut run = Run::begin(plan(), Limits::TARGET, &mut boot).unwrap();
        assert_eq!(
            run.raise(&mut clock, &mut table, &mut boot),
            End::Held(612 * MHZ)
        );
        // Work that was shorter than the time between two looks.
        table.time += 200;
        assert_eq!(run.look_now(&mut clock, &mut table, &mut boot), None);
        let looked = table.looked;
        assert_eq!(run.look_if_due(&mut clock, &mut table, &mut boot), None);
        assert_eq!(table.looked, looked, "not due: no look");
        table.always = Some(look(5_000, 3_300, 40_000));
        assert_eq!(
            run.look_now(&mut clock, &mut table, &mut boot),
            Some(End::FellBack)
        );
        assert_eq!(clock.hz, 306 * MHZ);
        assert!(!boot.may_work());
        // Over: nothing more is looked at or asked for.
        let asked = clock.log.len();
        assert_eq!(
            run.look_now(&mut clock, &mut table, &mut boot),
            Some(End::FellBack)
        );
        assert_eq!(clock.log.len(), asked);
    }

    #[test]
    fn a_stage_that_does_not_start_from_its_rate_asks_for_nothing() {
        let (mut clock, mut table) = (Clock::new(), Table::new());
        clock.hz = 918 * MHZ;
        let (end, boot) = go(&mut clock, &mut table);
        assert_eq!(end, End::NotRaised);
        assert!(clock.log.is_empty() && table.loads == 0);
        assert_eq!(table.events, [Event::Before(Ok(918 * MHZ))]);
        assert!(boot.may_work());
    }

    /// The one stage that sets all three: a second rate joins the first, and
    /// when one of them falls back the other goes back as well.
    #[test]
    fn a_second_rate_joins_only_a_stage_that_has_begun_and_goes_back_with_it() {
        let mut boot = Boot::new();
        assert!(Run::also(plan(), Limits::TARGET, &boot).is_none());
        let (mut first, mut second, mut table) = (Clock::new(), Clock::new(), Table::new());
        let mut one = Run::begin(plan(), Limits::TARGET, &mut boot).unwrap();
        assert_eq!(
            one.raise(&mut first, &mut table, &mut boot),
            End::Held(612 * MHZ)
        );
        assert!(one.is_raised());
        let mut two = Run::also(plan(), Limits::TARGET, &boot).unwrap();
        assert!(!two.is_raised());
        // The second falls back at its first step: too much power.
        table.phase = 0;
        table.script = vec![(2, 5, look(5_000, 3_300, 40_000))];
        assert_eq!(two.raise(&mut second, &mut table, &mut boot), End::FellBack);
        assert_eq!(second.hz, 306 * MHZ);
        assert!(one.is_raised() && !boot.may_work());
        assert_eq!(
            one.abandon(&mut first, &mut table, &mut boot),
            End::FellBack
        );
        assert_eq!(first.hz, 306 * MHZ);
        assert!(!one.is_raised());
        // Once more changes nothing, and no rate joins a stage that fell back.
        let before = first.log.len();
        assert_eq!(
            one.abandon(&mut first, &mut table, &mut boot),
            End::NotRaised
        );
        assert_eq!(first.log.len(), before);
        assert!(Run::also(plan(), Limits::TARGET, &boot).is_none());
        // A rate that cannot be given back stops.
        let (mut clock, mut table, mut boot) = (Clock::new(), Table::new(), Boot::new());
        let mut run = Run::begin(plan(), Limits::TARGET, &mut boot).unwrap();
        run.raise(&mut clock, &mut table, &mut boot);
        clock.back_fails = true;
        assert_eq!(run.abandon(&mut clock, &mut table, &mut boot), End::Stopped);
    }

    /// The memory: the power controller moves it by itself, so "the rate
    /// before" is any rate up to the floor's.
    struct Memory {
        held: bool,
        /// What it reads without a floor, one reading after the other. The last
        /// one stays.
        free: Vec<Result<u64, Error>>,
        /// The reading with this number under the floor, from 1, is this one.
        odd: Option<(u32, Result<u64, Error>)>,
        /// The firmware answers a floor of nothing, and keeps the floor.
        keeps: bool,
        /// What it reads in the load before the floor.
        under_load: Option<u64>,
        reads: u32,
        log: Vec<&'static str>,
    }

    const FLOOR: u64 = 2133 * MHZ;

    impl Memory {
        fn new() -> Self {
            Self {
                held: false,
                free: vec![Ok(204 * MHZ)],
                odd: None,
                keeps: false,
                under_load: None,
                reads: 0,
                log: Vec::new(),
            }
        }
        /// After the floor was given back.
        fn then_reads(free: &[u64]) -> Self {
            let mut memory = Self::new();
            // The readings before and after the first load, and the one right
            // after the request.
            memory.free = vec![Ok(204 * MHZ), Ok(204 * MHZ), Ok(FLOOR)];
            memory.free.extend(free.iter().map(|hz| Ok(*hz)));
            memory
        }
    }

    impl Rate for Memory {
        fn read(&mut self) -> Result<u64, Error> {
            if self.held {
                self.reads += 1;
                return match self.odd {
                    Some((number, read)) if number == self.reads => read,
                    _ => Ok(FLOOR),
                };
            }
            if let (Some(hz), true) = (self.under_load, self.log.is_empty()) {
                // The first reading is before the load.
                self.under_load = Some(hz);
                self.reads += 1;
                return Ok(if self.reads == 1 { 204 * MHZ } else { hz });
            }
            if self.free.len() > 1 {
                self.free.remove(0)
            } else {
                self.free[0]
            }
        }
        fn round(&mut self, hz: u64) -> Result<u64, Error> {
            Ok(hz)
        }
        fn set(&mut self, hz: u64) -> Result<u64, Error> {
            self.log.push("set");
            (self.held, self.reads) = (true, 0);
            Ok(hz)
        }
        fn back(&mut self) -> Result<u64, Error> {
            self.log.push("back");
            self.held = self.keeps;
            Ok(0)
        }
        fn is_at_rest(&self, hz: u64, _: u64) -> bool {
            hz != 0 && hz <= FLOOR
        }
        fn moves_by_itself(&self) -> bool {
            true
        }
    }

    fn hold_memory(memory: &mut Memory, table: &mut Table) -> (End, Run<'static>, Boot) {
        const STEP: [u64; 1] = [FLOOR];
        let plan = Plan::new(0, &STEP, &STEP, FLOOR).unwrap();
        let mut boot = Boot::new();
        let mut run = Run::begin(plan, Limits::TARGET, &mut boot).unwrap();
        (run.raise(memory, table, &mut boot), run, boot)
    }

    #[test]
    fn a_rate_that_moves_by_itself_starts_at_any_rate_at_rest() {
        for (hz, end) in [
            (665_600 * HZ, End::Held(FLOOR)),
            (FLOOR, End::Held(FLOOR)),
            (3199 * MHZ, End::NotRaised),
            (0, End::NotRaised),
        ] {
            let (mut memory, mut table) = (Memory::new(), Table::new());
            memory.free = vec![Ok(hz)];
            assert_eq!(hold_memory(&mut memory, &mut table).0, end, "{hz}");
            assert_eq!(memory.log.is_empty(), end == End::NotRaised);
        }
    }

    /// The first load is told with the rate that it really ended at, and above
    /// the target nothing is asked for on top of it.
    #[test]
    fn the_rate_told_for_a_load_is_the_one_read_at_its_end() {
        let (mut memory, mut table) = (Memory::new(), Table::new());
        memory.under_load = Some(FLOOR);
        assert_eq!(hold_memory(&mut memory, &mut table).0, End::Held(FLOOR));
        assert!(table.has(|e| *e == Event::Before(Ok(204 * MHZ))));
        let held = |e: &&Event| matches!(e, Event::Held(..));
        for event in table.events.iter().filter(held) {
            assert!(matches!(event, Event::Held(Ok(FLOOR), ..)), "{event:?}");
        }
        assert_eq!(table.events.iter().filter(held).count(), 2);
        let (mut memory, mut table) = (Memory::new(), Table::new());
        memory.under_load = Some(3199 * MHZ);
        assert_eq!(hold_memory(&mut memory, &mut table).0, End::NotRaised);
        assert!(memory.log.is_empty());
    }

    /// In the stage that sets all three rates another one has the looks for
    /// minutes. That is no gap when this one goes back. And only a rate that
    /// was read is told as read.
    #[test]
    fn a_floor_goes_back_well_after_another_rate_had_the_looks() {
        let (mut memory, mut table) = (Memory::new(), Table::new());
        let (_, mut run, mut boot) = hold_memory(&mut memory, &mut table);
        table.time += 120_000;
        let end = run.finish(None, &mut memory, &mut table, &mut boot);
        assert_eq!(end, End::Passed(204 * MHZ));
        assert!(table.has(|e| matches!(e, Event::Kept(FLOOR, _))));
        assert!(!table.has(|e| matches!(e, Event::FallBack(_))));
        assert!(boot.may_work());

        let (mut clock, mut table, mut boot) = (Clock::new(), Table::new(), Boot::new());
        let mut run = Run::begin(plan(), Limits::TARGET, &mut boot).unwrap();
        let end = run.raise(&mut clock, &mut table, &mut boot);
        assert!(matches!(end, End::Held(_)));
        run.finish(None, &mut clock, &mut table, &mut boot);
        assert!(!table.has(|e| matches!(e, Event::Kept(..))));
    }

    /// "Given back" is what a later reading shows, from the first one a second
    /// after the request to the tenth, and never the one right after it.
    #[test]
    fn a_floor_is_given_back_only_if_a_later_reading_is_lower() {
        let slow = |n: usize| {
            let mut reads = vec![FLOOR; n - 1];
            reads.push(FLOOR - 1);
            reads
        };
        for (reads, seconds) in [(slow(1), 1), (slow(4), 4), (slow(10), 10)] {
            let (mut memory, mut table) = (Memory::then_reads(&reads), Table::new());
            let (_, mut run, mut boot) = hold_memory(&mut memory, &mut table);
            let end = run.finish(None, &mut memory, &mut table, &mut boot);
            assert_eq!(end, End::Passed(FLOOR - 1), "{seconds}");
            let Some(Event::GivenBack(hz, ms)) = table.events.last() else {
                panic!("{:?}", table.events.last());
            };
            assert_eq!(*hz, FLOOR - 1);
            assert!((seconds * 1000..seconds * 1000 + 50).contains(ms), "{ms}");
            assert!(boot.may_work() && !table.has(|e| matches!(e, Event::NotConfirmed(_))));
        }
        // Too late by one reading; still held; lower at once and not later.
        let mut keeps = Memory::new();
        keeps.keeps = true;
        let mut flicker = Memory::then_reads(&[FLOOR]);
        flicker.free[2] = Ok(204 * MHZ);
        for mut memory in [Memory::then_reads(&slow(11)), keeps, flicker] {
            let mut table = Table::new();
            let (_, mut run, mut boot) = hold_memory(&mut memory, &mut table);
            let end = run.finish(None, &mut memory, &mut table, &mut boot);
            assert_eq!(end, End::NotConfirmed);
            assert_eq!(
                table.events.last(),
                Some(&Event::NotConfirmed(Some(Ok(FLOOR))))
            );
            // Asked for once, whatever the readings say.
            assert_eq!(memory.log, ["set", "back"]);
            // With looks all the time.
            let n = table
                .events
                .iter()
                .rposition(|e| matches!(e, Event::Back(_)));
            let told = table.events[n.unwrap()..]
                .iter()
                .filter(|e| matches!(e, Event::Looked(_)));
            assert!((9..=11).contains(&told.count()));
        }
        // No answer, or nothing, is not lower; above the target it is a stop.
        let (mut memory, mut table) = (Memory::then_reads(&[]), Table::new());
        memory.free.push(Err(Error::Timeout));
        let (_, mut run, mut boot) = hold_memory(&mut memory, &mut table);
        let end = run.finish(None, &mut memory, &mut table, &mut boot);
        assert_eq!(end, End::NotConfirmed);
        for hz in [3199 * MHZ, 0] {
            let (mut memory, mut table) = (Memory::then_reads(&[hz]), Table::new());
            let (_, mut run, mut boot) = hold_memory(&mut memory, &mut table);
            let end = run.finish(None, &mut memory, &mut table, &mut boot);
            assert_eq!(end, End::Stopped);
            assert!(!boot.may_work());
        }
    }

    #[test]
    fn the_looks_are_judged_while_a_floor_is_going_back() {
        for (bad, end) in [
            (look(5_000, 3_300, 40_000), End::FellBack),
            (look(5_000, 4_800, 40_000), End::Stopped),
        ] {
            let (mut memory, mut table) = (Memory::new(), Table::new());
            memory.keeps = true;
            let (_, mut run, mut boot) = hold_memory(&mut memory, &mut table);
            table.always = Some(bad);
            let ended = run.finish(None, &mut memory, &mut table, &mut boot);
            assert_eq!(ended, end);
            assert_eq!(memory.log, ["set", "back"], "not asked for twice");
            assert!(!boot.may_work() && table.fan == 1);
            assert_eq!(table.events.last(), Some(&Event::CutThePower));
        }
    }

    /// A fall back does not wait, and does not say more than it knows.
    #[test]
    fn a_fall_back_says_that_the_floor_is_not_confirmed_as_given_back() {
        let (mut memory, mut table) = (Memory::new(), Table::then(7, look(5_000, 3_300, 40_000)));
        let (end, _, boot) = hold_memory(&mut memory, &mut table);
        assert_eq!(end, End::FellBack);
        assert!(!boot.may_work());
        let n = table.events.len();
        assert_eq!(
            table.events[n - 3..],
            [
                Event::Back(Ok(204 * MHZ)),
                Event::NotConfirmed(None),
                Event::CutThePower
            ]
        );
        // Before the floor was asked for there is nothing to confirm.
        let (mut memory, mut table) = (Memory::new(), Table::new());
        table.always = Some(look(5_000, 3_300, 40_000));
        assert_eq!(hold_memory(&mut memory, &mut table).0, End::FellBack);
        assert!(!table.has(|e| matches!(e, Event::NotConfirmed(_))));
    }

    /// Under the floor the rate is read once a second, in the load and after
    /// it: another rate, higher or lower, or no answer, is a fall back.
    #[test]
    fn a_held_rate_that_reads_otherwise_later_falls_back() {
        // Reading 1 is the one right after the request.
        for odd in [
            Ok(3199 * MHZ),
            Ok(665_600 * HZ),
            Ok(FLOOR - 1),
            Err(Error::Timeout),
        ] {
            for number in [2, 6, 11, 12] {
                let (mut memory, mut table) = (Memory::new(), Table::new());
                memory.odd = Some((number, odd));
                let (end, _, boot) = hold_memory(&mut memory, &mut table);
                assert_eq!(end, End::FellBack, "{number} {odd:?}");
                assert!(!boot.may_work());
                assert_eq!(memory.log, ["set", "back"]);
                let cause = match odd {
                    Ok(reported) => Cause::OtherRate {
                        promised: FLOOR,
                        reported,
                    },
                    Err(error) => Cause::Refused(error),
                };
                assert!(table.has(|e| *e == Event::FallBack(cause)));
            }
        }
        // In the work after the load: a second later, and at the last look.
        for due in [true, false] {
            let (mut memory, mut table) = (Memory::new(), Table::new());
            let (end, mut run, mut boot) = hold_memory(&mut memory, &mut table);
            assert_eq!(end, End::Held(FLOOR));
            // Once a second in 10 s, one at its end and the one before it.
            assert!((11..=12).contains(&memory.reads), "{}", memory.reads);
            memory.odd = Some((memory.reads + 1, Ok(3199 * MHZ)));
            let end = if due {
                table.time += 1000;
                run.look_if_due(&mut memory, &mut table, &mut boot)
            } else {
                run.look_now(&mut memory, &mut table, &mut boot)
            };
            assert_eq!(end, Some(End::FellBack));
        }
        // The last reading is told before the floor goes back.
        let (mut memory, mut table) = (Memory::new(), Table::new());
        let (_, mut run, mut boot) = hold_memory(&mut memory, &mut table);
        assert_eq!(run.look_now(&mut memory, &mut table, &mut boot), None);
        let reads = memory.reads - 1;
        run.finish(None, &mut memory, &mut table, &mut boot);
        assert!(table.has(|e| *e == Event::Kept(FLOOR, reads)));
    }

    /// A bus error, or a sensor that is given up, seen after a look.
    #[test]
    fn trouble_gives_back_what_is_raised_and_ends_the_work() {
        for phase in [1, 2] {
            let (mut clock, mut table) = (Clock::new(), Table::new());
            table.trouble_at = Some((phase, 3));
            let (end, boot) = go(&mut clock, &mut table);
            assert_eq!(end, End::FellBack);
            assert_eq!((table.phase, table.looked), (phase, 4));
            let cause = Cause::Trouble("trouble, as the test asked");
            assert!(table.has(|e| *e == Event::FallBack(cause)));
            assert!(!boot.may_work() && table.fan == 1);
            assert_eq!(clock.hz, 306 * MHZ);
        }
    }

    /// What a kernel for the board offers, by name, and that nothing else gets
    /// through the check beside it.
    #[test]
    fn the_board_image_offers_exactly_these_stages() {
        const WANTED: &[Stage] = &[Stage::T0, Stage::T1, Stage::T2];
        assert!(Image::BOARD.offers_exactly(WANTED));
        for stage in Stage::ALL {
            assert_eq!(Image::BOARD.holds(stage), WANTED.contains(&stage));
            if WANTED.contains(&stage) {
                continue;
            }
            // One stage more, and one in the place of another.
            let mut more = Image::BOARD.stages.to_vec();
            more.push((stage, &[]));
            assert!(!Image { stages: &more }.offers_exactly(WANTED), "{stage:?}");
            more.remove(0);
            assert!(!Image { stages: &more }.offers_exactly(WANTED), "{stage:?}");
        }
        // One less, and a list of rates.
        let less = &Image::BOARD.stages[1..];
        assert!(!Image { stages: less }.offers_exactly(WANTED));
        let mut rates = Image::BOARD.stages.to_vec();
        rates.last_mut().unwrap().1 = &[2133];
        assert!(!Image { stages: &rates }.offers_exactly(WANTED));
        assert!(!Image::TARGET.offers_exactly(WANTED));
    }
}
