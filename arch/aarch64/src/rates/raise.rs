// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The target stages of OpenSpec `orin-llm-speed-v1`, which change a rate:
//!
//! | Line in `\gpu\stage.txt` | What it does |
//! |---|---|
//! | `t2` | holds the memory at 2133 MHz by a floor, and takes the floor back |
//! | `t3` | writes the working core's rate number for 1420.8 MHz, and writes the old number back |
//! | `t4` | asks for the state of the GPU's power domain and, only if the answer is "off", sends the one strap that switches two of the GPU's four units off; then looks at what the GPU shows. No clock is raised |
//! | `t4 408`, `t4 612` | the same, and then the GPU's core clock in steps to that rate and back to 306 MHz |
//! | `t5` | all three in one boot |
//!
//! On the board the power controller has answered "on" for the GPU's power
//! domain at every start. So, as things stand, no strap is sent there: `t4`
//! and `t5` end with nothing changed (owner decision 22 of the change).
//!
//! Each line is its own switch, and without one nothing here runs. A line
//! acts only if this boot has read for itself what stages T0 and T1 read, and
//! the answers permit it (`stage::Readings`): so every one of these boots
//! begins with T0's block and T1's sensor. The rules by which a rate rises,
//! is looked at and goes back are `stage::Run`'s, and the requests are those
//! of `smallaios_kernel::tegra234::raise` and no others.
//!
//! **Where `t2` raises.** With `10` in `\gpu\step.txt` the stage only reads at
//! first. The GPU's step 9 calls [`raise_with`] once its case 1 has passed, and
//! gives its own launches as the load: 10 s at the memory's own rate, the
//! floor, and 10 s with it. Step 10 then answers with the floor held, and
//! [`after_gpu_steps`] takes it back, whatever the steps' end was. While it is
//! held the memory's rate is read once a second, and another one is a fall
//! back. That it is given back is said only when a later reading, one to ten
//! seconds after the request, is lower. If the steps
//! failed, that is a wrong result to the stage. In QEMU a boot without step 10
//! raises at once, with a load that only takes time.
//!
//! **A kernel for the board holds `t2` and no other of these stages**, and it
//! is a candidate: the visit needs the second review and the owner's go (tasks
//! 10.3 and 10.4). For the others something is missing as well:
//!
//! - `t3` has only the stand-in's load. On the board it must be the CPU's
//!   answer, and a wrong token of it must reach the stage;
//! - `t4`: the GPU driver starts four units and no other number. So in a boot
//!   with the strap the GPU's steps end after step 2, which only identifies it;
//! - `t5` needs both.
//!
//! Lowering a CPU that the boot left above the target is not built either: it
//! waits for owner decision 12.

use smallaios_kernel::tegra234::gpu::{CLK_EMC, CLK_GPC0, GPC_FIRST_HZ, PG_DOMAIN_GPU};
use smallaios_kernel::tegra234::raise::{
    self, Change, CpuPlan, Floor, CPU_TARGET_HZ, GPC_STEP_HZ, GPC_TARGET_HZ, MEMORY_TARGET_HZ,
    STRAP_TWO_TPCS_OFF,
};
use smallaios_kernel::tegra234::stage::{
    Bench, Boot, Cause, End, Event, Plan, Rate, Readings, Run,
};

use super::*;

static ACTIVE: Slot<Active> = Slot::new();

const MEMORY_STEPS: [u64; 1] = [MEMORY_TARGET_HZ];
const CPU_STEPS: [u64; 1] = [CPU_TARGET_HZ];
const GPC_STEPS: [u64; 2] = [GPC_STEP_HZ, GPC_TARGET_HZ];
/// The last step of the GPU that only identifies it.
const IDENTIFY_STEP: u32 = 2;
/// The step in which the model answers on the GPU. The one before it gives the
/// load of `t2`.
const ANSWER_STEP: u32 = smallaios_arch_nvidia::tegra234::ANSWER_STEP;
/// The units of GPC 0.
const TPCS: u32 = 4;

#[cfg(feature = "rates-test")]
const SECONDS: u64 = crate::rates_test::LOAD_SECONDS;
#[cfg(not(feature = "rates-test"))]
const SECONDS: u64 = stage::LOAD_SECONDS;

fn hz(answer: Result<rates::Reply, Error>) -> Result<u64, Error> {
    answer.and_then(|reply| rates::rate(&reply).ok_or(Error::BadReply))
}

/// The memory's rate. The power controller moves it by itself, so there is
/// no one rate before the stage: any rate up to the floor's is at rest.
struct Memory;

impl Rate for Memory {
    fn read(&mut self) -> Result<u64, Error> {
        hz(heat::read_rates(Read::Rate(CLK_EMC)))
    }
    /// There is no "round rate" for the memory. That its table holds the
    /// rate was read in this boot, or the stage would not have begun.
    fn round(&mut self, rate: u64) -> Result<u64, Error> {
        Ok(rate)
    }
    fn set(&mut self, _: u64) -> Result<u64, Error> {
        hz(heat::change(Change::HoldMemory))
    }
    fn back(&mut self) -> Result<u64, Error> {
        hz(heat::change(Change::ReleaseMemory))
    }
    fn is_at_rest(&self, hz: u64, _: u64) -> bool {
        hz != 0 && hz <= MEMORY_TARGET_HZ
    }
    fn moves_by_itself(&self) -> bool {
        true
    }
}

/// The working core's rate, and that of every core started after it.
struct Cpu {
    plan: CpuPlan,
    limits: CpuLimits,
    cluster: u32,
    core: u32,
    /// The cores whose register was written, by bit.
    written: u8,
}

impl Cpu {
    fn register(&self, core: u32) -> Option<u64> {
        Some(rates::CCPLEX_BASE + u64::from(rates::cpu_number_offset(self.cluster, core)?))
    }

    fn counters(&self, core: u32) -> Option<u64> {
        Some(rates::CCPLEX_BASE + u64::from(rates::cpu_counters_offset(self.cluster, core)?))
    }

    /// The rate that a core's register gives, in Hz.
    fn by_number(&self, core: u32) -> Result<u64, Error> {
        let address = self.register(core).ok_or(Error::BadReply)?;
        let value = hardware::read32(address).map_err(|_| Error::BadReply)?;
        if value & !rates::CPU_N_MASK != 0 {
            return Err(Error::BadReply);
        }
        let khz = self.limits.khz(value as u16);
        say(format_args!(
            "CPU: rate register of core {core} reads {value:#x}, N = {value}, which is {khz} kHz"
        ));
        Ok(u64::from(khz) * 1000)
    }

    /// The rate of a core as its register gives it, if its two counters
    /// agree within 5 %; else the rate that the counters show.
    fn seen(&self, core: u32) -> Result<u64, Error> {
        let by_number = self.by_number(core)?;
        let measured = self.counters(core).and_then(measure_cpu);
        let measured = u64::from(measured.ok_or(Error::BadReply)?) * 1000;
        if measured.abs_diff(by_number) * 20 > by_number {
            say(format_args!(
                "CPU: the counters show another rate than the number gives: the rate is not \
                 confirmed"
            ));
            return Ok(measured);
        }
        Ok(by_number)
    }

    fn write(&mut self, core: u32, value: u32) -> Result<(), Error> {
        if !SETS_CPU {
            return Err(Error::NotPermitted);
        }
        let address = self.register(core).ok_or(Error::BadReply)?;
        say_next(format_args!(
            "writing N = {value} to the rate register of core {core} at {address:#x}"
        ));
        self.written |= 1 << core;
        hardware::write32(address, value).map_err(|why| {
            say(format_args!("CPU: rate register not written: {why}"));
            Error::BadReply
        })?;
        settle();
        Ok(())
    }

    /// A further core is about to compute: its register is written first,
    /// and its rate measured. Only the test calls it: no code starts a
    /// second core yet (`orin-baremetal-llm-cpu-v1`).
    #[cfg(feature = "rates-test")]
    fn core_starts(&mut self, core: u32) {
        say(format_args!(
            "CPU: core {core} starts while the CPU is at the target: its rate number is written \
             before it computes"
        ));
        if self.write(core, self.plan.value_raised()).is_ok() {
            let _ = self.seen(core);
        }
    }
}

impl Rate for Cpu {
    fn read(&mut self) -> Result<u64, Error> {
        self.seen(self.core)
    }
    /// The number was computed from the firmware's own answer, within its
    /// limits and on a step that Linux uses: this is the rate it gives.
    fn round(&mut self, _: u64) -> Result<u64, Error> {
        Ok(u64::from(self.limits.khz(self.plan.number())) * 1000)
    }
    fn set(&mut self, _: u64) -> Result<u64, Error> {
        self.write(self.core, self.plan.value_raised())?;
        self.by_number(self.core)
    }
    fn back(&mut self) -> Result<u64, Error> {
        let (mut result, written) = (Ok(()), self.written);
        for core in (0..rates::CPU_CORES_IN_CLUSTER).filter(|core| written >> core & 1 == 1) {
            result = result.and(self.write(core, self.plan.value_before()));
        }
        result?;
        self.by_number(self.core)
    }
}

/// Wait after a write of a rate number: three times the time that Linux
/// gives the cluster to get there, which is 0.9 ms. Without it the counters
/// may still show the rate before, and a good rate would be taken for a
/// wrong one.
fn settle() {
    let wait = frequency() * u64::from(raise::CPU_SETTLE_MICROSECONDS) * 3 / 1_000_000 + 1;
    let start = counter();
    while counter().wrapping_sub(start) < wait {
        core::hint::spin_loop();
    }
}

/// The GPU's core clock, with the number of units that the GPU showed.
struct Gpc {
    units: u32,
}

impl Rate for Gpc {
    fn read(&mut self) -> Result<u64, Error> {
        hz(heat::read_rates(Read::Rate(CLK_GPC0)))
    }
    fn round(&mut self, rate: u64) -> Result<u64, Error> {
        hz(heat::read_rates(Read::Round(CLK_GPC0, rate)))
    }
    fn set(&mut self, hz_asked: u64) -> Result<u64, Error> {
        if !SETS_GPU {
            return Err(Error::NotPermitted);
        }
        hz(heat::change(Change::Gpc {
            hz: hz_asked,
            units: self.units,
        }))
    }
    fn back(&mut self) -> Result<u64, Error> {
        self.set(GPC_FIRST_HZ)
    }
}

struct Told(Result<u64, Error>);

impl fmt::Display for Told {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Ok(hz) => write!(f, "{hz} Hz"),
            Err(error) => write!(f, "{}", refusal(error)),
        }
    }
}

struct Why(Cause);

impl fmt::Display for Why {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Cause::Limit(sign, look) => write!(
                f,
                "{}: {}; {}",
                sign,
                Shown(look.power),
                Degrees(look.millidegrees)
            ),
            Cause::Refused(error) => write!(f, "the request was not done: {}", refusal(error)),
            Cause::OtherRate { promised, reported } => write!(
                f,
                "the rate reported is {reported} Hz, and {promised} Hz was promised"
            ),
            Cause::WrongResult(what) => write!(f, "a wrong result: {what}"),
            Cause::Trouble(what) => f.write_str(what),
            Cause::BackNotAnswered => {
                f.write_str("the request for the rate before was not answered or not held")
            }
        }
    }
}

/// The rest of the board for `stage::Run`: the sensor, the load, serial.
struct Table {
    sensor: Sensor,
    /// The rate that is being changed, for serial.
    what: &'static str,
    /// A rate fell back, or the stage stopped.
    fell: bool,
    stopped: bool,
    /// The rate before was asked for, and no reading shows that it is back.
    unconfirmed: bool,
    /// The sensor is not read again in this boot.
    given_up: bool,
}

/// The table with its load: the GPU's launches, or the stand-in's.
struct Loaded<'t, 'l> {
    table: &'t mut Table,
    launch: Option<Launch<'l>>,
}

/// One launch of the GPU, from its step 9. An error says that the GPU failed.
type Launch<'l> = &'l mut (dyn FnMut() -> Result<(), &'static str> + 'l);

impl Bench for Loaded<'_, '_> {
    fn now(&mut self) -> u64 {
        self.table.now()
    }
    fn frequency(&self) -> u64 {
        self.table.frequency()
    }
    fn look(&mut self) -> Look {
        self.table.look()
    }
    /// A launch takes half a millisecond, and looks after temperature, PMU and
    /// heartbeat itself.
    fn load(&mut self) -> Result<(), &'static str> {
        match &mut self.launch {
            Some(launch) => launch(),
            None => self.table.load(),
        }
    }
    fn rest(&mut self) {
        self.table.rest();
    }
    fn trouble(&mut self) -> Option<&'static str> {
        self.table.trouble()
    }
    fn fan_full(&mut self) {
        self.table.fan_full();
    }
    fn tell(&mut self, event: Event) {
        self.table.tell(event);
    }
}

impl Bench for Table {
    fn now(&mut self) -> u64 {
        counter()
    }
    fn frequency(&self) -> u64 {
        frequency()
    }
    /// The temperature is asked for anew with each look. An answer that does
    /// not come makes the look one that failed.
    fn look(&mut self) -> Look {
        Look {
            millidegrees: heat::millidegrees_now(),
            ..self.sensor.look()
        }
    }
    fn load(&mut self) -> Result<(), &'static str> {
        self.rest();
        hardware::load()
    }
    fn rest(&mut self) {
        crate::cooling::wait(frequency() / 25);
        breathe();
    }
    fn trouble(&mut self) -> Option<&'static str> {
        if hardware::bus_error() {
            Some(BUS_ERROR)
        } else if self.sensor.silence.is_final() {
            Some("10 looks at the sensor in a row failed")
        } else {
            None
        }
    }
    fn fan_full(&mut self) {
        say(format_args!(
            "fan: at full speed, as it has been since the start"
        ));
    }
    fn tell(&mut self, event: Event) {
        let what = self.what;
        match event {
            Event::Before(rate) => say(format_args!("{what}: rate before: {}", Told(rate))),
            Event::Baseline => say(format_args!("{what}: load at the rate before, with looks")),
            Event::Rounded(step, answer) => say(format_args!(
                "{what}: what a request for {step} Hz would give: {}",
                Told(answer)
            )),
            Event::NotAsked(step) => say(format_args!(
                "{what}: the step to {step} Hz is not asked for: it would be rounded to another \
                 rate"
            )),
            Event::NotSeen(step) => say(format_args!(
                "{what}: the step to {step} Hz is not asked for: the load before it had a look \
                 that failed, or no look"
            )),
            Event::Asked(step, answer) => say(format_args!(
                "{what}: asked for {step} Hz: {}",
                Told(answer)
            )),
            Event::Seen(rate) => say(format_args!("{what}: rate seen after it: {}", Told(rate))),
            Event::Looked(look) => say(format_args!(
                "VDD_IN: {}; {}",
                Shown(look.power),
                Degrees(look.millidegrees)
            )),
            Event::Held(rate, highest, looks, gap) => say(format_args!(
                "{what}: held {}: at most {}, in {looks} looks, the longest gap {gap} ms",
                Told(rate),
                Shown(highest)
            )),
            Event::Kept(hz, reads) => say(format_args!(
                "{what}: the last rate read while it was held: {hz} Hz, as in all {reads} readings"
            )),
            Event::FallBack(cause) => {
                self.fell = true;
                say(format_args!("{what}: FALL BACK, {}", Why(cause)));
            }
            Event::Back(rate) => say(format_args!(
                "{what}: asked for the rate before; seen after it: {}",
                Told(rate)
            )),
            Event::GivenBack(hz, ms) => say(format_args!(
                "{what}: GIVEN BACK, seen at {hz} Hz {ms} ms after the request"
            )),
            Event::NotConfirmed(last) => {
                self.unconfirmed = true;
                match last {
                    Some(rate) => say(format_args!(
                        "{what}: NOT CONFIRMED that it is given back. The last later reading: {}. \
                         Only a power cut ends it for certain",
                        Told(rate)
                    )),
                    None => say(format_args!(
                        "{what}: NOT CONFIRMED that it is given back: a reading right after the \
                         request proves nothing. Only a power cut ends it for certain"
                    )),
                }
            }
            Event::Stop(cause) => {
                self.stopped = true;
                say(format_args!("{what}: STOP, {}", Why(cause)));
            }
            Event::CutThePower => say(format_args!(
                "No further answer or launch in this boot. Cut the power"
            )),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Strap {
    /// This stage has none, or did not get to it.
    NotSent,
    Taken,
    Refused,
}

/// A stage that has begun, until its rates are back.
struct Active {
    stage: Stage,
    /// The rate that the GPU's core clock is to end at, or 0.
    gpc_mhz: u32,
    boot: Boot,
    table: Table,
    memory: Option<Run<'static>>,
    cpu: Option<(Cpu, Run<'static>)>,
    gpc: Option<(Gpc, Run<'static>)>,
    strap: Strap,
    /// The masks of TPCs and of FBPs that the GPU showed as switched off.
    units: Option<(Option<u32>, Option<u32>)>,
    /// The highest rate that the GPU's core clock was held at.
    gpc_held: u64,
    /// A part fell back, stopped, was refused or was not raised.
    failed: bool,
    /// The memory's floor comes only with the GPU's launches as its load.
    waits_for_gpu: bool,
}

impl Active {
    fn name(&self) -> &'static str {
        self.stage.name()
    }

    /// A run for one more rate of this stage.
    fn join(&mut self, plan: Result<Plan<'static>, &'static str>) -> Option<Run<'static>> {
        let plan = match plan {
            Ok(plan) => plan.with_seconds(SECONDS),
            Err(why) => {
                say(format_args!(
                    "{}: {why}. Nothing is asked for",
                    self.table.what
                ));
                self.failed = true;
                return None;
            }
        };
        // Those of this stage: `begin_sensor` took them from it.
        let limits = self.table.sensor.watch.limits();
        let first = self.memory.is_none() && self.cpu.is_none() && self.gpc.is_none();
        let run = if first {
            Run::begin(plan, limits, &mut self.boot)
        } else {
            Run::also(plan, limits, &self.boot)
        };
        if run.is_none() {
            self.failed = true;
        }
        run
    }

    /// What the end of a raise means for the stage. True if the rate is held.
    fn judge(&mut self, end: End) -> bool {
        let what = self.table.what;
        match end {
            End::Held(hz) => {
                say(format_args!("{what}: held at {hz} Hz, within the limits"));
                true
            }
            End::NotRaised => {
                say(format_args!("{what}: not raised; nothing was asked for"));
                self.failed = true;
                false
            }
            _ => {
                self.failed = true;
                false
            }
        }
    }

    fn raise_memory(&mut self, launch: Option<Launch<'_>>) -> bool {
        self.table.what = "memory";
        // No one rate before: see `Memory`.
        let plan = Plan::new(0, &MEMORY_STEPS, &MEMORY_STEPS, MEMORY_TARGET_HZ);
        let Some(mut run) = self.join(plan) else {
            return false;
        };
        let table = &mut self.table;
        let end = run.raise(&mut Memory, &mut Loaded { table, launch }, &mut self.boot);
        self.memory = Some(run);
        self.judge(end)
    }

    fn raise_cpu(&mut self, mut cpu: Cpu) -> bool {
        self.table.what = "CPU";
        let from = u64::from(cpu.limits.khz(cpu.plan.before())) * 1000;
        let plan = Plan::new(from, &CPU_STEPS, &CPU_STEPS, CPU_TARGET_HZ);
        let Some(mut run) = self.join(plan) else {
            return false;
        };
        let end = run.raise(&mut cpu, &mut self.table, &mut self.boot);
        #[cfg(feature = "rates-test")]
        if matches!(end, End::Held(_)) && crate::rates_test::second_core_starts() {
            cpu.core_starts(cpu.core + 1);
        }
        self.cpu = Some((cpu, run));
        self.judge(end)
    }

    /// The one strap. It goes only while the power controller says that the
    /// GPU's power is off: the question is asked again here, right before it,
    /// and the client refuses the strap after any other answer.
    fn send_strap(&mut self) {
        if !SETS_GPU {
            return;
        }
        if !gpu_power_reads_off() {
            say(format_args!(
                "strap: not sent. It may go only before the GPU's power is on, and the power \
                 controller does not say that it is off. The GPU is not started in this boot"
            ));
            self.strap = Strap::Refused;
            self.failed = true;
            return;
        }
        say_next(format_args!(
            "asking the power controller for the strap: TPCs 2 and 3 of the GPU off (message 68, \
             id 3, value {STRAP_TWO_TPCS_OFF:#x})"
        ));
        match heat::change(Change::TwoUnits) {
            Ok(_) => {
                say(format_args!(
                    "strap: taken. What the GPU shows is read in its step 2"
                ));
                self.strap = Strap::Taken;
            }
            Err(error) => {
                say(format_args!(
                    "strap: {}. The GPU is not started in this boot. A start without the stage \
                     line starts it with all four units, as before",
                    refusal(error)
                ));
                self.strap = Strap::Refused;
                self.failed = true;
            }
        }
    }

    /// After the GPU's step 2: what it shows, and then its clock.
    fn after_gpu(&mut self) {
        if self.strap != Strap::Taken {
            return;
        }
        if self.failed {
            say(format_args!(
                "the stage went back while the GPU's steps ran: its clock is not raised"
            ));
            return;
        }
        let Some((Some(tpcs_off), fbps_off)) = self.units else {
            say(format_args!(
                "the GPU did not show its units: it is not used in this boot, and no clock is \
                 raised"
            ));
            self.failed = true;
            return;
        };
        let units = TPCS - (tpcs_off & ((1 << TPCS) - 1)).count_ones();
        if tpcs_off != STRAP_TWO_TPCS_OFF {
            say(format_args!(
                "the GPU shows {units} TPCs (mask {tpcs_off:#x} off), not the two that were \
                 asked for: it is not used in this boot, and no clock is raised"
            ));
            self.failed = true;
            return;
        }
        match fbps_off {
            Some(mask) => say(format_args!(
                "the GPU shows two TPCs, 0 and 1 (mask {tpcs_off:#x} off), as asked for; FBPs off: \
                 mask {mask:#x}"
            )),
            None => say(format_args!(
                "the GPU shows two TPCs, 0 and 1 (mask {tpcs_off:#x} off), as asked for"
            )),
        }
        if self.gpc_mhz == 0 {
            say(format_args!(
                "two units at 306 MHz: this line raises no clock"
            ));
            return;
        }
        self.table.what = "GPU core clock";
        let target = u64::from(self.gpc_mhz) * 1_000_000;
        if let Some(why) = raise::gpc_refusal(target, Some(units)) {
            say(format_args!("GPU core clock: {why}"));
            self.failed = true;
            return;
        }
        let steps: &'static [u64] = if target == GPC_STEP_HZ {
            &GPC_STEPS[..1]
        } else {
            &GPC_STEPS
        };
        let plan = Plan::new(GPC_FIRST_HZ, steps, &GPC_STEPS, target);
        let Some(mut run) = self.join(plan) else {
            return;
        };
        #[cfg(feature = "rates-test")]
        crate::rates_test::gpc_begins();
        let mut gpc = Gpc { units };
        let end = run.raise(&mut gpc, &mut self.table, &mut self.boot);
        self.gpc = Some((gpc, run));
        if let End::Held(hz) = end {
            self.gpc_held = hz;
        }
        self.judge(end);
    }

    /// One part went wrong: every rate that is still raised goes back.
    fn give_up(&mut self) {
        let Self {
            memory,
            cpu,
            gpc,
            table,
            boot,
            ..
        } = self;
        if let Some((rate, run)) = gpc {
            table.what = "GPU core clock";
            let _ = run.abandon(rate, table, boot);
        }
        if let Some((rate, run)) = cpu {
            table.what = "CPU";
            let _ = run.abandon(rate, table, boot);
        }
        if let Some(run) = memory {
            table.what = "memory";
            let _ = run.abandon(&mut Memory, table, boot);
        }
        if !boot.may_work() {
            no_more_work();
        }
        // The looks of the rest of the boot begin anew: nothing is raised.
        let now = counter();
        table.sensor.watch = Watch::new(table.sensor.watch.limits());
        table.sensor.watch.next_step(now);
        table.sensor.last_look = now;
    }

    /// A look while the boot's work runs at the raised rates.
    fn look(&mut self) {
        let Self {
            memory,
            cpu,
            gpc,
            table,
            boot,
            ..
        } = self;
        // The rate raised last has the looks; the others go back with it.
        let end = match (gpc, cpu, memory) {
            (Some((rate, run)), ..) if run.is_raised() => {
                table.what = "GPU core clock";
                run.look_if_due(rate, table, boot)
            }
            (_, Some((rate, run)), _) if run.is_raised() => {
                table.what = "CPU";
                run.look_if_due(rate, table, boot)
            }
            (.., Some(run)) if run.is_raised() => {
                table.what = "memory";
                run.look_if_due(&mut Memory, table, boot)
            }
            _ => {
                self.look_without_a_rate();
                return;
            }
        };
        if end.is_some() {
            self.failed = true;
            self.give_up();
            say(format_args!(
                "stage {}: it went back while the boot's work ran",
                self.name()
            ));
        }
    }

    /// A look while this stage holds no rate: before its first request, or after
    /// it went back. As in stage T1, but a sensor that is given up ends the work
    /// as well: this stage may not go on to raise a rate without it.
    fn look_without_a_rate(&mut self) {
        if self.table.given_up {
            return;
        }
        look_and_tell(&mut self.table.sensor);
        let Some(why) = self.table.trouble() else {
            return;
        };
        self.table.given_up = true;
        self.failed = true;
        say(format_args!(
            "stage {} ends: {why}. The sensor is not read again in this boot. Resets of its bus \
             controller after a message that went wrong: {}",
            self.name(),
            BUS_RESETS.load(Relaxed)
        ));
        no_more_work();
    }

    /// The last look before the rates go back, due or not: work that was
    /// shorter than the time between two looks is looked at all the same.
    fn last_look(&mut self) {
        let Self {
            memory,
            cpu,
            gpc,
            table,
            boot,
            ..
        } = self;
        let end = match (gpc, cpu, memory) {
            (Some((rate, run)), ..) if run.is_raised() => {
                table.what = "GPU core clock";
                run.look_now(rate, table, boot)
            }
            (_, Some((rate, run)), _) if run.is_raised() => {
                table.what = "CPU";
                run.look_now(rate, table, boot)
            }
            (.., Some(run)) if run.is_raised() => {
                table.what = "memory";
                run.look_now(&mut Memory, table, boot)
            }
            _ => None,
        };
        if end.is_some() {
            self.failed = true;
            say(format_args!(
                "stage {}: the last look of the boot's work was outside the limits",
                self.name()
            ));
        }
    }

    /// The stage's rates are held: what every look of the boot's work begins
    /// with.
    fn work_begins(&mut self) {
        say(format_args!(
            "stage {}: the boot goes on with what was changed, with looks; every rate before is \
             asked for when its work ends",
            self.name()
        ));
        #[cfg(feature = "rates-test")]
        crate::rates_test::work_begins();
        // What is told beside an answer counts from here.
        let sensor = &mut self.table.sensor;
        (sensor.highest, sensor.looks, sensor.failed) = (None, 0, 0);
    }

    /// The work of the boot is over: every rate goes back. `wrong` names a
    /// wrong result of that work.
    fn finish(&mut self, wrong: Option<&'static str>) {
        #[cfg(feature = "rates-test")]
        crate::rates_test::work_ends();
        if self.waits_for_gpu {
            say(format_args!(
                "memory: the GPU's steps did not get to the load, so no floor was asked for"
            ));
            self.failed = true;
        }
        if wrong.is_none() && !self.failed {
            self.last_look();
        }
        if self.failed {
            self.give_up();
        }
        let Self {
            memory,
            cpu,
            gpc,
            table,
            boot,
            failed,
            ..
        } = self;
        let mut done = |end: End| *failed |= !matches!(end, End::Passed(_));
        if let Some((rate, run)) = gpc {
            if run.is_raised() {
                table.what = "GPU core clock";
                done(run.finish(wrong, rate, table, boot));
            }
        }
        if let Some((rate, run)) = cpu {
            if run.is_raised() {
                table.what = "CPU";
                done(run.finish(wrong, rate, table, boot));
            }
        }
        if let Some(run) = memory {
            if run.is_raised() {
                table.what = "memory";
                done(run.finish(wrong, &mut Memory, table, boot));
            }
        }
        if !boot.may_work() {
            no_more_work();
        }
        self.failed |= wrong.is_some();
        let name = self.name();
        let gpu = matches!(self.stage, Stage::T4 | Stage::T5);
        let wanted = match self.stage {
            Stage::T5 => GPC_TARGET_HZ,
            _ => u64::from(self.gpc_mhz) * 1_000_000,
        };
        if self.failed {
            say(format_args!(
                "stage {name}: not passed: {}",
                if self.table.stopped {
                    "it stopped"
                } else if self.table.fell {
                    "it fell back"
                } else if self.table.unconfirmed {
                    "nothing shows that the rate before is back. Cut the power"
                } else {
                    "it did not get to what the line asks for"
                }
            ));
        } else if gpu && self.units.is_none() {
            say(format_args!(
                "stage {name}: not passed: the GPU was not started in this boot, so nobody saw \
                 what the strap did. It needs \\gpu\\step.txt with step 2"
            ));
        } else if gpu && self.gpc_held < wanted {
            say(format_args!(
                "stage {name}: ended with the GPU's core clock held at {} Hz at most, below the \
                 {wanted} Hz of the line: not at the target. Every rate before is back",
                self.gpc_held.max(GPC_FIRST_HZ)
            ));
        } else if gpu && wanted == 0 {
            say(format_args!(
                "stage {name}: two units shown at 306 MHz. The GPU's start with two units is not \
                 built, so nothing ran on them"
            ));
        } else {
            say(format_args!(
                "stage {name}: passed, and every rate before is back"
            ));
        }
        if self.strap == Strap::Taken {
            say(format_args!(
                "the strap is not taken back: it stays until the power is cut. The next start \
                 must be a cold one without the stage line, and must show four units again"
            ));
        }
    }
}

/// Ask the power controller for the state of the GPU's power domain, and say
/// the answer. True only for the answer "off": an answer of "on", a refusal
/// and silence are all not that. The answer is what this side last asked the
/// domain to be, and the header says that it "may not reflect the physical
/// state" (`bpmp-abi.h`, `cmd_pg_get_state_response`): "off" is the best
/// this kernel can know, and what the GPU shows afterwards is the proof.
fn gpu_power_reads_off() -> bool {
    match heat::ask_for_gpu(Request::PowerState(PG_DOMAIN_GPU)) {
        Ok([state, _]) => {
            say(format_args!(
                "GPU power domain, as it was last asked to be: {} (answer {state}). \
                 This kernel has not asked for it yet",
                if state == 0 { "off" } else { "on" }
            ));
            state == 0
        }
        Err(error) => {
            say(format_args!("GPU power domain: {}", refusal(error)));
            false
        }
    }
}

/// Begin the stage that the file names. Call once, with the fan and the
/// timer running, before any answer and before the GPU's power is asked for.
pub(super) fn begin(stage: Stage, gpc_mhz: u32) {
    let name = stage.name();
    say(format_args!(
        "stage {name}: first what stages t0 and t1 read, in this boot. Nothing is changed before \
         both are done"
    ));
    let block = read_first();
    let sensor = begin_sensor(stage);
    let cpu = if SETS_CPU { cpu_of(&block) } else { None };
    let mut readings = Readings {
        asked: true,
        sensor: false,
        memory_offers_target: block.memory_offers_target,
        memory_floor_known: block.knows_memory && block.knows_floor,
        memory_floor_chosen: Floor::chosen().is_some(),
        cpu_number: cpu.is_some(),
        strap_known: block.knows_strap,
    };
    let mut sensor = match sensor {
        Ok(sensor) => sensor,
        Err(why) => {
            say(format_args!(
                "stage {name} ends: {why}. Without the sensor no rate is raised, and nothing is \
                 asked for; the boot goes on as without the line"
            ));
            return;
        }
    };
    let look = sensor.look();
    say(format_args!(
        "VDD_IN: {}; {}",
        Shown(look.power),
        Degrees(look.millidegrees)
    ));
    if !sensor.as_started {
        say(format_args!(
            "the sensor is not set up as after power on, so a look may be an old value: no rate \
             is raised on it. A cold start sets it up anew"
        ));
    }
    let verdict = sensor.watch.look(look, counter(), frequency());
    readings.sensor = Readings::sensor_read(sensor.as_started, look, verdict);
    if let Err(why) = readings.permit(stage) {
        say(format_args!(
            "stage {name} ends: {why}. Nothing is asked for, and the boot goes on as without the \
             line"
        ));
        SENSOR.put(sensor);
        return;
    }
    // The strap is sent only in a boot that will also read what it did.
    if matches!(stage, Stage::T4 | Stage::T5) && gpu::permitted_steps() < IDENTIFY_STEP {
        say(format_args!(
            "stage {name} ends: \\gpu\\step.txt does not permit the GPU's step {IDENTIFY_STEP}, so \
             nobody would see what the strap did. Nothing is asked for, and the boot goes on as \
             without the line"
        ));
        SENSOR.put(sensor);
        return;
    }
    // And only while the GPU's power is off. That is asked before anything is
    // raised, so that a boot in which the strap may not go changes nothing.
    if matches!(stage, Stage::T4 | Stage::T5) && !gpu_power_reads_off() {
        say(format_args!(
            "stage {name} ends: the strap may go only before the GPU's power is on, and the power \
             controller does not say that it is off. Nothing is asked for, and the boot goes on \
             as without the line"
        ));
        SENSOR.put(sensor);
        return;
    }
    // The memory's floor is for the GPU, so its load is the GPU's.
    let waits_for_gpu = stage == Stage::T2 && gpu::permitted_steps() >= ANSWER_STEP;
    if !waits_for_gpu && !hardware::HAS_STAND_IN_LOAD {
        say(format_args!(
            "stage {name} ends: it has no load. Stage t2 needs \\gpu\\step.txt with {ANSWER_STEP}, \
             and the others have none yet. Nothing is asked for, and the boot goes on as without \
             the line"
        ));
        SENSOR.put(sensor);
        return;
    }
    let mut active = Active {
        stage,
        gpc_mhz: if stage == Stage::T5 {
            raise::GPC_TARGET_MHZ
        } else {
            gpc_mhz
        },
        boot: Boot::new(),
        table: Table {
            sensor,
            what: "",
            fell: false,
            stopped: false,
            unconfirmed: false,
            given_up: false,
        },
        memory: None,
        cpu: None,
        gpc: None,
        strap: Strap::NotSent,
        units: None,
        gpc_held: 0,
        failed: false,
        waits_for_gpu,
    };
    if waits_for_gpu {
        say(format_args!(
            "stage {name}: the memory's floor comes after the GPU's step {}, with its launches as \
             the load. Until then nothing is changed",
            ANSWER_STEP - 1
        ));
        ACTIVE.put(active);
        return;
    }
    let mut goes_on = true;
    if matches!(stage, Stage::T2 | Stage::T5) {
        goes_on = active.raise_memory(None);
    }
    if let (true, true, Stage::T3 | Stage::T5, Some(cpu)) = (SETS_CPU, goes_on, stage, cpu) {
        goes_on = active.raise_cpu(cpu);
    }
    if goes_on && matches!(stage, Stage::T4 | Stage::T5) {
        active.send_strap();
    }
    if active.failed {
        // Says at the end of the boot's work how the stage ended.
        active.give_up();
    } else {
        active.work_begins();
    }
    ACTIVE.put(active);
}

/// The one write that stage T3 may make, from this boot's readings.
fn cpu_of(block: &Block) -> Option<Cpu> {
    // The register is the working core's own, and the limits are cluster
    // 0's: the two must belong together before a number is computed.
    let (cluster, core) = this_core();
    if !rates::limits_are_for(cluster) {
        say(format_args!(
            "CPU: the working core is in cluster {cluster}, and the limits were asked for cluster \
             {}: nothing may be written",
            rates::CPU_CLUSTER
        ));
        return None;
    }
    let (limits, (_, value)) = (block.limits?, block.register?);
    block.counters?;
    let plan = match CpuPlan::new(&limits, value) {
        Ok(plan) => plan,
        Err(why) => {
            say(format_args!("CPU: {why}: nothing may be written"));
            return None;
        }
    };
    if plan.before() >= plan.number() {
        say(format_args!(
            "CPU: the boot left N = {}, which is {} kHz: at or above the target. Lowering it is \
             not built and waits for owner decision 12: nothing may be written",
            plan.before(),
            limits.khz(plan.before())
        ));
        return None;
    }
    Some(Cpu {
        plan,
        limits,
        cluster,
        core,
        written: 0,
    })
}

/// Every look at the stage that has begun goes through here. An image without
/// a stage that changes a rate can have none: then what such a stage would do
/// is not called from anywhere, and the compiler leaves its requests out.
fn with_active<R>(use_it: impl FnOnce(&mut Option<Active>) -> R) -> Option<R> {
    if RAISES {
        ACTIVE.with(use_it)
    } else {
        None
    }
}

/// The looks of a stage that has begun. False if there is none, so that the
/// looks of stage T1 run instead.
pub(super) fn poll() -> bool {
    // Busy means: the stage itself is at work, and looks for itself.
    if !RAISES {
        return false;
    }
    with_active(|slot| match slot {
        Some(active) => {
            active.look();
            true
        }
        None => false,
    })
    .unwrap_or(true)
}

/// The sensor of a stage that has begun.
pub(super) fn with_sensor<R>(use_it: impl FnOnce(&mut Sensor) -> R) -> Option<R> {
    with_active(|slot| {
        let active = slot.as_mut().filter(|active| !active.table.given_up);
        active.map(|active| use_it(&mut active.table.sensor))
    })
    .flatten()
}

/// How many of the GPU's steps may run in this boot.
pub fn gpu_steps(limit: u32) -> u32 {
    with_active(|slot| match slot {
        Some(active) if matches!(active.stage, Stage::T4 | Stage::T5) => {
            if active.strap != Strap::Taken {
                say(format_args!(
                    "The GPU is not started in this boot: stage {} did not get its strap",
                    active.name()
                ));
                return 0;
            }
            if limit > IDENTIFY_STEP {
                say(format_args!(
                    "The GPU's start with two units is not built yet: its steps end after \
                         step {IDENTIFY_STEP} in this boot"
                ));
            }
            limit.min(IDENTIFY_STEP)
        }
        _ => limit,
    })
    .unwrap_or(limit)
}

/// From the GPU's step 2: the masks of the units that are switched off.
pub fn units_shown(tpcs_off: Option<u32>, fbps_off: Option<u32>) {
    let _ = with_active(|slot| {
        if let Some(active) = slot {
            active.units = Some((tpcs_off, fbps_off));
        }
    });
}

/// From the GPU's step 9, before step 10: a stage that waited for it raises
/// its rate now, and `launch` is the load. If it goes back, the gate for work is
/// closed when this returns, and the GPU's steps end.
pub fn raise_with(launch: &mut dyn FnMut() -> Result<(), &'static str>) {
    let _ = with_active(|slot| {
        let Some(active) = slot else {
            return;
        };
        // After a stop or a lost sensor nothing is raised. The gate for work is
        // closed then, so the steps should not have got here.
        if active.failed || !may_work() || !core::mem::take(&mut active.waits_for_gpu) {
            return;
        }
        active.raise_memory(Some(launch));
        if active.failed {
            active.give_up();
        } else {
            active.work_begins();
        }
    });
}

/// After the GPU's steps: its clock, if the stage has one to raise, and then
/// the end of the stage. `wrong` says that they failed: then no clock is
/// raised on top of that.
pub fn after_gpu_steps(wrong: Option<&'static str>) {
    let _ = with_active(|slot| {
        if let (Some(active), true, None) = (slot, SETS_GPU, wrong) {
            active.after_gpu();
        }
    });
    end(wrong);
}

/// The work of the boot is over: the stage asks for every rate before, and
/// says how it ended. Does nothing in a boot without such a stage, or twice.
pub fn work_ended() {
    end(None);
}

fn end(wrong: Option<&'static str>) {
    let Some(Some(mut active)) = with_active(Option::take) else {
        return;
    };
    active.finish(wrong);
    // The looks go on, as after stage T1, and begin anew.
    if active.table.given_up {
        return;
    }
    let now = counter();
    let mut sensor = active.table.sensor;
    sensor.watch = Watch::new(sensor.watch.limits());
    sensor.watch.next_step(now);
    sensor.last_look = now;
    SENSOR.put(sensor);
}
