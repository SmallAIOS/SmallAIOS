// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The stages of OpenSpec `orin-llm-speed-v1` that only read: the board's
//! rates (T0) and the module's power sensor (T1). This file is the board;
//! what may be asked, how the sensor is read and what its readings mean is in
//! `smallaios_kernel::tegra234::{rates, i2c, ina3221, power, stage}`.
//!
//! Nothing here runs, and nothing is printed, unless the file
//! `\gpu\stage.txt` beside the kernel names one stage. This image holds T0
//! and T1 only, and no rate is on any of its lists: no line of that file can
//! make it ask for a rate.
//!
//! - T0 asks the power controller the questions of `rates::Read::ALL`, reads
//!   the working core's rate number and its two counters, and reads the two
//!   pin registers of the sensor's bus. The GPU's two unit masks follow in
//!   step 2 of the GPU, if `\gpu\step.txt` permits that step.
//! - T1 is offered only once T0 is recorded as passed on the board
//!   ([`RECORDED`]). It reads the pins and ends if they are not set for the
//!   bus; switches the bus controller's clock on if it is off, and resets the
//!   controller as Linux's driver does; sets the controller up; and then
//!   reads the sensor at least four times a second for the rest of the boot.
//!   It writes no register of the sensor and no pin register.
//!
//! With `rates-test`, on QEMU, there is one more stage, `drill`: the rules by
//! which a later stage raises a rate (`stage::Run`), against stand-ins.

#![cfg(all(feature = "orin-rates", not(feature = "contained"), target_os = "uefi"))]

#[cfg(all(feature = "cooling-test", not(feature = "rates-test")))]
compile_error!("`orin-rates` on QEMU needs `rates-test`: there is no such hardware there");

use core::cell::UnsafeCell;
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering::Relaxed};

use smallaios_kernel::tegra234::bpmp::{Error, Request};
use smallaios_kernel::tegra234::i2c::{self, Bus};
use smallaios_kernel::tegra234::ina3221::{self, Register};
use smallaios_kernel::tegra234::power::{Limits, Look, Power, Verdict, Watch};
use smallaios_kernel::tegra234::rates::{self, CpuLimits, Read, Reply};
use smallaios_kernel::tegra234::stage::{self, Image, Stage, MAX_STAGE_FILE, TARGET_CPU_KHZ};

use crate::cooling::{counter, frequency};
use crate::uefi::{Handle, Status, SystemTable};
use crate::{gpu, heat, tick, uart};

#[cfg(feature = "rates-test")]
use crate::rates_test as hardware;
#[cfg(not(feature = "rates-test"))]
use board as hardware;

/// The stages that the repository records as passed on the board. A stage
/// enters this list in the commit that records its board task (8.4 for T0),
/// and only then is the stage after it offered.
const RECORDED: &[Stage] = &[];

/// What this image holds.
#[cfg(not(feature = "rates-test"))]
const IMAGE: Image<'static> = Image::READS;
#[cfg(feature = "rates-test")]
const IMAGE: Image<'static> = crate::rates_test::IMAGE;

const NONE: u8 = 0;
const T0: u8 = 1;
const T1: u8 = 2;
#[cfg(feature = "rates-test")]
const DRILL: u8 = 3;

/// The stage that the file names and that is offered.
static STAGE: AtomicU8 = AtomicU8::new(NONE);
/// The rate in MHz that the line names, or 0.
static MHZ: AtomicU32 = AtomicU32::new(0);
/// Set by a fall back or a stop: no answer and no launch runs in this boot.
static NO_MORE_WORK: AtomicBool = AtomicBool::new(false);

struct Console;

impl Write for Console {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        uart::puts(text);
        Ok(())
    }
}

pub(crate) fn say(line: fmt::Arguments<'_>) {
    let _ = writeln!(Console, "[rate] {line}");
}

/// Before something that may stop the chip, so that serial shows what it was.
fn say_next(line: fmt::Arguments<'_>) {
    let _ = writeln!(Console, ">> [rate] {line}");
    uart::flush();
}

/// Thousandths as `5.064`.
struct Milli(u32);

impl fmt::Display for Milli {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{:03}", self.0 / 1000, self.0 % 1000)
    }
}

struct Shown(Option<Power>);

impl fmt::Display for Shown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(power) => write!(
                f,
                "{} V, {} A, {} W",
                Milli(power.millivolts),
                Milli(power.milliamps),
                Milli(power.milliwatts())
            ),
            None => f.write_str("unknown"),
        }
    }
}

struct Degrees(Option<i32>);

impl fmt::Display for Degrees {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(value) => {
                let (negative, whole, tenth) = smallaios_kernel::thermal::tenths(value);
                write!(f, "{}{whole}.{tenth} C", if negative { "-" } else { "" })
            }
            None => f.write_str("temperature unknown"),
        }
    }
}

fn recorded(stage: Stage) -> bool {
    #[cfg(feature = "rates-test")]
    if crate::rates_test::recorded(stage) {
        return true;
    }
    RECORDED.contains(&stage)
}

/// Read the stage file. Without one nothing is said and nothing is done.
///
/// # Safety
/// As for [`gpu::read_limit`].
pub unsafe fn read_stage(image: Handle, system_table: *const SystemTable) {
    let mut buffer = [0; MAX_STAGE_FILE + 1];
    // SAFETY: as the caller promises.
    let read = unsafe {
        let services = &*(*system_table).boot_services;
        gpu::read_small(services, image, "stage.txt", &mut buffer)
    };
    let length = match read {
        Ok(length) => length,
        Err((_, Status::NOT_FOUND)) => return,
        Err((what, status)) => {
            say(format_args!(
                "\\gpu\\stage.txt: {what} failed, status={:#x}: no stage runs",
                status.0
            ));
            return;
        }
    };
    let line = match stage::parse(&buffer[..length]) {
        Ok(Some(line)) => line,
        Ok(None) => {
            say(format_args!(
                "\\gpu\\stage.txt names no stage: no stage runs"
            ));
            return;
        }
        Err(why) => {
            say(format_args!("\\gpu\\stage.txt: {why}: no stage runs"));
            return;
        }
    };
    match stage::offer(line, &IMAGE, recorded) {
        Ok(stage) => {
            say(format_args!(
                "Stage {}, from \\gpu\\stage.txt",
                stage.name()
            ));
            #[cfg(feature = "rates-test")]
            crate::rates_test::stage_named();
            MHZ.store(line.mhz.unwrap_or(0), Relaxed);
            STAGE.store(
                match stage {
                    Stage::T0 => T0,
                    Stage::T1 => T1,
                    #[cfg(feature = "rates-test")]
                    Stage::Drill => DRILL,
                    // `IMAGE` holds no other.
                    _ => NONE,
                },
                Relaxed,
            );
        }
        Err(why) => say(format_args!(
            "\\gpu\\stage.txt, stage {}: {why}: no stage runs, and nothing is asked for",
            line.stage.name()
        )),
    }
}

/// Whether step 2 of the GPU also reads the two masks of units in force.
pub(crate) fn reads_units() -> bool {
    STAGE.load(Relaxed) == T0
}

/// Whether an answer or a launch may still start in this boot.
pub fn may_work() -> bool {
    !NO_MORE_WORK.load(Relaxed)
}

/// Let the temperature monitor and the heartbeat run.
fn breathe() {
    heat::poll();
    tick::heartbeat_if_due();
}

/// Run the stage that the file names. Call once, with the fan and the timer
/// running, before any answer.
pub fn run() {
    match STAGE.load(Relaxed) {
        T0 => read_first(),
        T1 => {
            say(format_args!(
                "stage t1: the module's power sensor is read; no register of it is written"
            ));
            match begin_sensor() {
                Ok(sensor) => {
                    SENSOR.put(sensor);
                    say(format_args!(
                        "stage t1: VDD_IN is looked at from now on, and told once a second"
                    ));
                    // The first look, before anything else begins.
                    breathe();
                }
                Err(why) => say(format_args!(
                    "stage t1 ends: {why}. Nothing more is changed, and no stage that raises a \
                     rate is offered"
                )),
            }
        }
        #[cfg(feature = "rates-test")]
        DRILL => drill::run(u64::from(MHZ.load(Relaxed))),
        _ => {}
    }
    #[cfg(feature = "rates-test")]
    if STAGE.load(Relaxed) != NONE {
        crate::rates_test::report();
    }
}

fn refusal(error: Error) -> impl fmt::Display {
    struct Why(Error);
    impl fmt::Display for Why {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self.0 {
                // What the firmware answers for a message, a command or a
                // clock that it does not have.
                Error::Refused(-19) => f.write_str("not known"),
                Error::Refused(code) => write!(f, "refused, error {code}"),
                other => write!(f, "no answer, {}", other.name()),
            }
        }
    }
    Why(error)
}

fn yes(value: bool) -> &'static str {
    if value {
        "yes"
    } else {
        "no"
    }
}

/// Stage T0. Asks and reads; changes nothing.
fn read_first() {
    say(format_args!(
        "stage t0: questions and reads only, nothing is changed"
    ));
    let mut limits = None;
    for read in Read::ALL.into_iter().chain([Read::KNOWS_STRAP]) {
        let answer = heat::read_rates(read);
        if let (Read::CpuLimits(_), Ok(reply)) = (read, &answer) {
            limits = rates::cpu_limits(reply);
        }
        tell_answer(read, answer);
        breathe();
    }
    tell_cpu(limits);
    let _ = read_pins();
    say(format_args!(
        "stage t0: the block is complete but for the GPU's two masks of units, which step 2 of \
         the GPU reads if \\gpu\\step.txt permits it"
    ));
}

fn tell_answer(read: Read, answer: Result<Reply, Error>) {
    let reply = match answer {
        Ok(reply) => reply,
        Err(error) => {
            let why = refusal(error);
            match read {
                Read::Rate(clock) => say(format_args!("clock {clock} rate: {why}")),
                Read::IsEnabled(clock) => say(format_args!("clock {clock} state: {why}")),
                Read::Info(clock) => say(format_args!("clock {clock} info: {why}")),
                Read::FmaxAtVmin(clock) => say(format_args!(
                    "clock {clock} highest rate at the lowest voltage: {why}"
                )),
                Read::Round(clock, hz) => say(format_args!(
                    "clock {clock} round rate for {} MHz: {why}",
                    hz / 1_000_000
                )),
                Read::MemoryTable => say(format_args!("memory table (message 31): {why}")),
                Read::MemoryCommand(command) => {
                    say(format_args!("message 83, command {command}: {why}"))
                }
                Read::CpuLimits(cluster) => say(format_args!(
                    "CPU cluster {cluster} limits (message 67): {why}"
                )),
                Read::OverCurrent => say(format_args!("over-current alarms (message 84): {why}")),
                Read::CutOff(zone) => {
                    say(format_args!("cut-off temperature of zone {zone}: {why}"))
                }
                Read::Knows(message) => say(format_args!("message {message}: {why}")),
            }
            return;
        }
    };
    let hz = rates::rate(&reply);
    match read {
        Read::Rate(clock) => match hz {
            Some(hz) => say(format_args!("clock {clock} rate: {hz} Hz")),
            None => say(format_args!("clock {clock} rate: the answer is no rate")),
        },
        Read::IsEnabled(clock) => say(format_args!(
            "clock {clock} state: {}",
            if reply[0] != 0 { "on" } else { "off" }
        )),
        Read::Info(clock) => {
            let info = rates::clock_info(&reply);
            say(format_args!(
                "clock {clock} info: name {}, parent {}, {} parents, flags {:#x}; rate change of \
                 the parent denied: {}; change of state denied: {}",
                info.name(),
                info.parent,
                info.parents,
                info.flags,
                yes(info.rate_change_denied()),
                yes(info.state_change_denied())
            ));
        }
        Read::FmaxAtVmin(clock) => match hz {
            Some(hz) => say(format_args!(
                "clock {clock} highest rate at the lowest voltage: {hz} Hz"
            )),
            None => say(format_args!(
                "clock {clock} highest rate at the lowest voltage: the answer is no rate"
            )),
        },
        Read::Round(clock, asked) => match hz {
            Some(hz) => say(format_args!(
                "clock {clock} round rate for {} MHz: {hz} Hz, {}",
                asked / 1_000_000,
                if hz == asked {
                    "exactly"
                } else {
                    "another rate: a step to it would not be asked for"
                }
            )),
            None => say(format_args!(
                "clock {clock} round rate for {} MHz: the answer is no rate",
                asked / 1_000_000
            )),
        },
        Read::MemoryTable => match rates::memory_table(&reply) {
            Some(rows) => {
                say(format_args!(
                    "memory table (message 31): {} rates",
                    reply[0]
                ));
                for (khz, nanoseconds) in rows {
                    say(format_args!(
                        "memory table: {khz} kHz, a change to it takes {nanoseconds} ns"
                    ));
                }
            }
            None => say(format_args!(
                "memory table (message 31): the answer names {} rates, more than a table holds",
                reply[0]
            )),
        },
        Read::MemoryCommand(command) => say(format_args!("message 83, command {command}: known")),
        Read::CpuLimits(cluster) => match rates::cpu_limits(&reply) {
            Some(limits) => {
                say(format_args!(
                    "CPU cluster {cluster} limits (message 67): reference {} Hz, input divider \
                     {}, post divider {}, N from {} to {}, Linux's step {}; so {} to {} kHz",
                    limits.reference_hz,
                    limits.input_divider,
                    limits.post_divider,
                    limits.lowest,
                    limits.highest,
                    limits.step(),
                    limits.khz(limits.lowest),
                    limits.khz(limits.highest)
                ));
                match limits.number_for(TARGET_CPU_KHZ) {
                    Some(number) => say(format_args!(
                        "CPU: N for {TARGET_CPU_KHZ} kHz would be {number}: within the limits \
                         and on one of Linux's steps. Not written"
                    )),
                    None => say(format_args!(
                        "CPU: no N within the limits and on Linux's steps gives exactly \
                         {TARGET_CPU_KHZ} kHz"
                    )),
                }
            }
            None => say(format_args!(
                "CPU cluster {cluster} limits (message 67): the answer makes no sense"
            )),
        },
        Read::OverCurrent => {
            for (alarm, (slows, fired)) in rates::over_current(&reply).enumerate() {
                say(format_args!(
                    "over-current alarm {alarm}: slows the chip: {}; fired {fired} times",
                    yes(slows)
                ));
            }
        }
        Read::CutOff(zone) => match rates::cut_off(&reply) {
            Some(value) => say(format_args!(
                "cut-off temperature of zone {zone}: {}",
                Degrees(Some(value))
            )),
            None => say(format_args!(
                "cut-off temperature of zone {zone}: the answer is no temperature"
            )),
        },
        Read::Knows(message) => say(format_args!("message {message}: known")),
    }
}

/// The working core's rate number and the rate that its two counters show.
fn tell_cpu(limits: Option<CpuLimits>) {
    let mpidr: u64;
    // SAFETY: reading this register has no side effects.
    unsafe {
        core::arch::asm!("mrs {}, mpidr_el1", out(reg) mpidr,
            options(nomem, nostack, preserves_flags))
    };
    let (cluster, core) = rates::core_of(mpidr);
    let (Some(number), Some(counters)) = (
        rates::cpu_number_offset(cluster, core),
        rates::cpu_counters_offset(cluster, core),
    ) else {
        say(format_args!(
            "CPU: core {core} of cluster {cluster} is none of this chip's: its rate is not read"
        ));
        return;
    };
    let address = rates::CCPLEX_BASE + u64::from(number);
    say_next(format_args!(
        "reading the rate number of core {core} of cluster {cluster} at {address:#x}"
    ));
    match hardware::read32(address) {
        Ok(value) => {
            let n = (value & rates::CPU_N_MASK) as u16;
            match limits {
                Some(limits) => say(format_args!(
                    "CPU: rate register reads {value:#x}, N = {n}, which is {} kHz",
                    limits.khz(n)
                )),
                None => say(format_args!(
                    "CPU: rate register reads {value:#x}, N = {n}; its rate is not known \
                     without the limits"
                )),
            }
        }
        Err(why) => say(format_args!("CPU: rate register not read: {why}")),
    }
    let address = rates::CCPLEX_BASE + u64::from(counters);
    say_next(format_args!("reading the two counters at {address:#x}"));
    let first = match hardware::read64(address) {
        Ok(first) => first,
        Err(why) => {
            say(format_args!("CPU: counters not read: {why}"));
            return;
        }
    };
    let start = counter();
    let mut second = first;
    // 16000 counts of the reference take 39 µs.
    while !rates::counters_are_apart(first, second)
        && counter().wrapping_sub(start) < frequency() / 100
    {
        second = hardware::read64(address).unwrap_or(first);
    }
    match rates::cpu_khz(first, second) {
        Some(khz) => say(format_args!("CPU: rate from its two counters: {khz} kHz")),
        None => say(format_args!(
            "CPU: the counters did not move far enough in 10 ms: {first:#x}, then {second:#x}"
        )),
    }
}

/// Read the two pin registers of the sensor's bus. `Ok` if both are set as
/// the bus needs them. Neither is written, here or anywhere.
fn read_pins() -> Result<(), &'static str> {
    let mut set = true;
    for (line, address) in [("clock", i2c::PIN_I2C2_SCL), ("data", i2c::PIN_I2C2_SDA)] {
        say_next(format_args!(
            "reading the pin register of the bus's {line} line at {address:#x}"
        ));
        match hardware::read32(address) {
            Ok(value) => {
                say(format_args!(
                    "pin of the {line} line: {value:#x}, set for the bus: {}",
                    yes(i2c::pin_is_set(value))
                ));
                set &= i2c::pin_is_set(value);
            }
            Err(why) => {
                say(format_args!("pin of the {line} line: not read: {why}"));
                set = false;
            }
        }
    }
    if set {
        Ok(())
    } else {
        Err(
            "the pins of the sensor's bus are not set for it, or cannot be read; they are left as \
             they are",
        )
    }
}

/// The sensor, once it is reached, and what its looks showed.
struct Sensor {
    bus: Bus<hardware::I2c>,
    watch: Watch,
    last_look: u64,
    last_told: u64,
    /// Since the last answer.
    highest: Option<Power>,
    looks: u32,
    failed: u32,
    /// The signs that were told already, by bit.
    told: u8,
}

impl Sensor {
    fn look(&mut self) -> Look {
        let power = ina3221::look(&mut self.bus);
        self.looks += 1;
        match power {
            Some(power) => {
                if self
                    .highest
                    .is_none_or(|highest| power.milliwatts() > highest.milliwatts())
                {
                    self.highest = Some(power);
                }
            }
            None => self.failed += 1,
        }
        Look {
            power,
            millidegrees: heat::millidegrees(),
        }
    }
}

/// For one user at a time, like the temperature sensor's slot.
struct Slot {
    busy: AtomicBool,
    sensor: UnsafeCell<Option<Sensor>>,
}

// SAFETY: `with` hands the contents to one caller at a time.
unsafe impl Sync for Slot {}

impl Slot {
    fn with<R>(&self, use_it: impl FnOnce(&mut Option<Sensor>) -> R) -> Option<R> {
        if self.busy.swap(true, core::sync::atomic::Ordering::Acquire) {
            return None;
        }
        // SAFETY: `busy` was clear and is now set, so this is the only
        // reference until it is cleared below.
        let result = use_it(unsafe { &mut *self.sensor.get() });
        self.busy
            .store(false, core::sync::atomic::Ordering::Release);
        Some(result)
    }

    fn put(&self, sensor: Sensor) {
        let _ = self.with(|slot| *slot = Some(sensor));
    }
}

static SENSOR: Slot = Slot {
    busy: AtomicBool::new(false),
    sensor: UnsafeCell::new(None),
};

fn ask_sensor_bus(what: &str, request: Request) -> Result<(), &'static str> {
    say_next(format_args!("asking the power controller: {what}"));
    match heat::ask_for_power_sensor(request) {
        Ok(_) => {
            say(format_args!("{what}: done"));
            Ok(())
        }
        Err(error) => {
            say(format_args!("{what}: {}", refusal(error)));
            Err("the power controller did not do what the sensor's bus needs")
        }
    }
}

/// Reach the sensor: pins, clock, reset, set-up, and its settings once.
fn begin_sensor() -> Result<Sensor, &'static str> {
    read_pins()?;
    breathe();
    let on = heat::read_rates(Read::IsEnabled(rates::CLK_I2C2));
    tell_answer(Read::IsEnabled(rates::CLK_I2C2), on);
    let on = matches!(on, Ok(reply) if reply[0] != 0);
    if !on {
        ask_sensor_bus(
            "clock 49, of the sensor's bus controller, on",
            Request::ClockEnable(rates::CLK_I2C2),
        )?;
    }
    let rate = heat::read_rates(Read::Rate(rates::CLK_I2C2));
    tell_answer(Read::Rate(rates::CLK_I2C2), rate);
    let Some(hz) = rate.ok().and_then(|reply| rates::rate(&reply)) else {
        return Err("the rate of the bus controller's clock is not known");
    };
    say(format_args!(
        "the bus would run at {} Hz; the clock's rate is not changed",
        i2c::bus_hz(hz)
    ));
    if !i2c::clock_is_usable(hz) {
        return Err(
            "the bus controller's clock gives no bus, or one faster than 400000 Hz; the \
                    controller is not touched",
        );
    }
    ask_sensor_bus(
        "reset 29, of the sensor's bus controller, put on and taken off again",
        Request::ResetModule(rates::RESET_I2C2),
    )?;
    breathe();
    say_next(format_args!(
        "setting up the bus controller at {:#x}",
        i2c::I2C2_BASE
    ));
    let mut bus = Bus::new(hardware::i2c()?, frequency() / 100);
    if let Err(error) = bus.set_up() {
        say(format_args!("bus controller: {}", error.name()));
        return Err("the bus controller could not be set up");
    }
    say_next(format_args!(
        "reading the sensor at address {:#x}",
        ina3221::INA_ADDRESS
    ));
    let settings = match ina3221::settings(&mut bus) {
        Ok(settings) => settings,
        Err(error) => {
            say(format_args!("sensor: {}", error.name()));
            return Err("the sensor does not answer");
        }
    };
    say(format_args!(
        "sensor: configuration {:#06x}, critical limit of VDD_IN {:#06x}, warning limit \
         {:#06x}; a limit is set in the sensor: {}; all as after power on: {}",
        settings.configuration,
        settings.critical,
        settings.warning,
        yes(settings.has_a_limit()),
        yes(settings.is_as_started())
    ));
    for (name, shunt, voltage) in [
        ("VDD_IN", Register::Shunt1, Register::Bus1),
        ("VDD_CPU_GPU_CV", Register::Shunt2, Register::Bus2),
        ("VDD_SOC", Register::Shunt3, Register::Bus3),
    ] {
        say(format_args!(
            "sensor: {name}: {}",
            Shown(ina3221::channel(&mut bus, shunt, voltage))
        ));
    }
    let now = counter();
    let mut watch = Watch::new(Limits::TARGET);
    watch.next_step(now);
    Ok(Sensor {
        bus,
        watch,
        last_look: now.wrapping_sub(frequency()),
        last_told: now.wrapping_sub(frequency()),
        highest: None,
        looks: 0,
        failed: 0,
        told: 0,
    })
}

/// The looks of stage T1, five times a second where the kernel gets here that
/// often. From the temperature monitor's poll: the idle loop and every
/// operator boundary. Does nothing in a boot without the sensor.
pub(crate) fn poll() {
    let _ = SENSOR.with(|slot| {
        let Some(sensor) = slot else { return };
        let now = counter();
        if now.wrapping_sub(sensor.last_look) < frequency() / stage::LOOKS_PER_SECOND {
            return;
        }
        sensor.last_look = now;
        let look = sensor.look();
        if now.wrapping_sub(sensor.last_told) >= frequency() {
            sensor.last_told = now;
            say(format_args!(
                "VDD_IN: {}; {}",
                Shown(look.power),
                Degrees(look.millidegrees)
            ));
        }
        // No rate was raised, so there is none to go back to: a sign of the
        // table is told, once, and the stage is not within its limits.
        let (sign, stops) = match sensor.watch.look(look, now, frequency()) {
            Verdict::Within => return,
            Verdict::FallBack(sign) => (sign, false),
            Verdict::Stop(sign) => (sign, true),
        };
        let bit = if stops { 0x80 } else { 1 << (sign as u8) };
        let news = sensor.told & bit == 0;
        sensor.told |= bit;
        if stops {
            if !NO_MORE_WORK.swap(true, Relaxed) || news {
                say(format_args!(
                    "STOP, {}: {}; {}. No further answer or launch in this boot; the fan is at \
                     full speed. Cut the power",
                    sign.name(),
                    Shown(look.power),
                    Degrees(look.millidegrees)
                ));
            }
        } else if news {
            say(format_args!(
                "outside the limits table, {}: {}; {}. No rate was raised, so none is taken \
                 back; the stage is not within its limits",
                sign.name(),
                Shown(look.power),
                Degrees(look.millidegrees)
            ));
        }
    });
}

/// Beside an answer: the module's input since the answer before. Says
/// nothing in a boot without a stage.
#[cfg(feature = "llm")]
pub(crate) fn say_power() {
    if STAGE.load(Relaxed) == NONE {
        return;
    }
    let told = SENSOR.with(|slot| {
        let Some(sensor) = slot else { return false };
        say(format_args!(
            "power: VDD_IN at most {}, in {} looks of which {} failed, the longest gap {} ms",
            Shown(sensor.highest),
            sensor.looks,
            sensor.failed,
            sensor.watch.longest_gap() * 1000 / frequency().max(1)
        ));
        sensor.highest = None;
        sensor.looks = 0;
        sensor.failed = 0;
        true
    });
    if told != Some(true) {
        say(format_args!("power: not measured"));
    }
}

/// The board's registers.
#[cfg(not(feature = "rates-test"))]
mod board {
    use smallaios_kernel::tegra234::i2c::{Registers, I2C2_BASE};

    use crate::cooling::counter;
    use crate::{one_page, platform};

    /// A device page in use, to map others like it.
    const LIKE: u64 = platform::UART_BASE as u64;

    /// Make sure the page of a register is mapped as device memory.
    fn reach(address: u64) -> Result<(), &'static str> {
        // SAFETY: every caller passes the address of a device register of
        // this chip, the serial port is in use, and the kernel runs on
        // UEFI's tables, mapped one to one. Only the one working core calls.
        unsafe { one_page::map_one_more(address & !0xFFF, LIKE) }.map(drop)
    }

    fn finish() {
        // SAFETY: a barrier has no other effect.
        unsafe { core::arch::asm!("dsb sy", options(nostack, preserves_flags)) };
    }

    /// Read a 32-bit register of the CPU's block or of the pins.
    pub fn read32(address: u64) -> Result<u32, &'static str> {
        reach(address)?;
        // SAFETY: mapped as device memory just now; reading these registers
        // changes nothing (sources.md, "Reading stage and power sensor").
        let value = unsafe { core::ptr::read_volatile(address as *const u32) };
        finish();
        Ok(value)
    }

    /// Read a core's two counters with one access, as Linux does.
    pub fn read64(address: u64) -> Result<u64, &'static str> {
        reach(address)?;
        // SAFETY: as above.
        let value = unsafe { core::ptr::read_volatile(address as *const u64) };
        finish();
        Ok(value)
    }

    /// The sensor's bus controller. Made only after its clock runs and its
    /// reset is off.
    pub struct I2c(());

    pub fn i2c() -> Result<I2c, &'static str> {
        reach(I2C2_BASE)?;
        Ok(I2c(()))
    }

    impl Registers for I2c {
        fn read(&mut self, offset: u32) -> u32 {
            // SAFETY: a register of the controller, whose page `i2c` mapped.
            let value =
                unsafe { core::ptr::read_volatile((I2C2_BASE + u64::from(offset)) as *const u32) };
            finish();
            value
        }
        fn write(&mut self, offset: u32, value: u32) {
            // SAFETY: as above. Only `i2c::Bus` writes, and only the
            // controller's own registers.
            unsafe {
                core::ptr::write_volatile((I2C2_BASE + u64::from(offset)) as *mut u32, value)
            };
            finish();
        }
        fn now(&mut self) -> u64 {
            counter()
        }
    }
}

/// QEMU only: one rate raised and taken back by the rules of `stage::Run`,
/// against the stand-ins of `rates_test.rs`. The rate is the GPC clock's, up
/// to 408 MHz, which the power controller client has always permitted.
#[cfg(feature = "rates-test")]
mod drill {
    use smallaios_kernel::tegra234::gpu::CLK_GPC0;
    use smallaios_kernel::tegra234::stage::{
        Bench, Boot, Cause, End, Event, Plan, Rate, Run, TARGET_GPC_MHZ,
    };

    use super::*;

    const FROM_HZ: u64 = 306_000_000;

    struct Gpc;

    fn hz(answer: Result<[u32; 2], Error>) -> Result<u64, Error> {
        answer.map(|[low, high]| u64::from(high) << 32 | u64::from(low))
    }

    impl Rate for Gpc {
        fn read(&mut self) -> Result<u64, Error> {
            hz(heat::ask_for_gpu(Request::ClockRate(CLK_GPC0)))
        }
        fn round(&mut self, rate: u64) -> Result<u64, Error> {
            hz(heat::ask_for_gpu(Request::RoundClockRate(CLK_GPC0, rate)))
        }
        fn set(&mut self, rate: u64) -> Result<u64, Error> {
            hz(heat::ask_for_gpu(Request::SetClockRate(CLK_GPC0, rate)))
        }
        fn back(&mut self) -> Result<u64, Error> {
            self.set(FROM_HZ)
        }
    }

    struct Table {
        sensor: Sensor,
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
                    sign.name(),
                    Shown(look.power),
                    Degrees(look.millidegrees)
                ),
                Cause::Refused(error) => {
                    write!(f, "the power controller: {}", refusal(error))
                }
                Cause::OtherRate { promised, reported } => write!(
                    f,
                    "the power controller reports {reported} Hz, and {promised} Hz was promised"
                ),
                Cause::WrongResult(what) => write!(f, "a wrong result: {what}"),
                Cause::BackNotAnswered => {
                    f.write_str("the request for the rate before was not answered or not held")
                }
            }
        }
    }

    impl Bench for Table {
        fn now(&mut self) -> u64 {
            counter()
        }
        fn frequency(&self) -> u64 {
            frequency()
        }
        fn look(&mut self) -> Look {
            self.sensor.look()
        }
        fn load(&mut self) -> Result<(), &'static str> {
            crate::cooling::wait(frequency() / 25);
            breathe();
            crate::rates_test::load()
        }
        fn fan_full(&mut self) {
            say(format_args!(
                "fan: at full speed, as it has been since the start"
            ));
        }
        fn tell(&mut self, event: Event) {
            match event {
                Event::Before(rate) => say(format_args!("rate before the stage: {}", Told(rate))),
                Event::Baseline => say(format_args!("load at the rate before, with looks")),
                Event::Rounded(step, answer) => {
                    say(format_args!("round rate for {step} Hz: {}", Told(answer)))
                }
                Event::NotAsked(step) => say(format_args!(
                    "step to {step} Hz is not asked for: it would be rounded to another rate"
                )),
                Event::Asked(step, answer) => {
                    say(format_args!("asked for {step} Hz: {}", Told(answer)))
                }
                Event::Seen(rate) => say(format_args!("rate read after it: {}", Told(rate))),
                Event::Looked(look) => say(format_args!(
                    "VDD_IN: {}; {}",
                    Shown(look.power),
                    Degrees(look.millidegrees)
                )),
                Event::Held(step, highest, looks, gap) => say(format_args!(
                    "held {step} Hz: at most {}, in {looks} looks, the longest gap {gap} ms",
                    Shown(highest)
                )),
                Event::FallBack(cause) => say(format_args!("FALL BACK, {}", Why(cause))),
                Event::Back(rate) => say(format_args!(
                    "asked for the rate before; read after it: {}",
                    Told(rate)
                )),
                Event::Stop(cause) => say(format_args!("STOP, {}", Why(cause))),
                Event::CutThePower => say(format_args!(
                    "No further answer or launch in this boot. Cut the power"
                )),
            }
        }
    }

    pub(super) fn run(mhz: u64) {
        say(format_args!(
            "stage drill, on QEMU only: the GPC clock from 306 MHz to {mhz} MHz and back"
        ));
        crate::rates_test::drill_begins();
        let sensor = match begin_sensor() {
            Ok(sensor) => sensor,
            Err(why) => {
                say(format_args!(
                    "stage drill ends: {why}. Without the sensor no rate is raised"
                ));
                return;
            }
        };
        let steps = [mhz * 1_000_000];
        let target = u64::from(TARGET_GPC_MHZ) * 1_000_000;
        let plan = match Plan::new(FROM_HZ, &steps, &crate::rates_test::LISTED_HZ, target) {
            Ok(plan) => plan.with_seconds(crate::rates_test::LOAD_SECONDS),
            Err(why) => {
                say(format_args!(
                    "stage drill ends: {why}. Nothing is asked for"
                ));
                return;
            }
        };
        let mut boot = Boot::new();
        let (mut rate, mut table) = (Gpc, Table { sensor });
        let Some(mut run) = Run::begin(plan, Limits::TARGET, &mut boot) else {
            return;
        };
        let mut end = run.raise(&mut rate, &mut table, &mut boot);
        if let End::Held(_) = end {
            end = run.finish(None, &mut rate, &mut table, &mut boot);
        }
        // A stage is not started twice in one boot.
        if Run::begin(plan, Limits::TARGET, &mut boot).is_some() {
            say(format_args!("ERROR: a second stage began in this boot"));
        }
        if !boot.may_work() {
            NO_MORE_WORK.store(true, Relaxed);
        }
        say(format_args!(
            "stage drill: {}",
            match end {
                End::Passed(_) => "passed, and the rate before is back",
                End::Held(_) => "held",
                End::NotRaised => "not raised; nothing was asked for",
                End::FellBack => "not passed: it fell back",
                End::Stopped => "not passed: it stopped",
            }
        ));
        // The looks go on, as after stage T1, and begin anew.
        let now = counter();
        let mut sensor = table.sensor;
        sensor.watch = Watch::new(Limits::TARGET);
        sensor.watch.next_step(now);
        sensor.last_look = now;
        SENSOR.put(sensor);
    }
}
