// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The stages of OpenSpec `orin-llm-speed-v1` on the board: the two that only
//! read, T0 (the board's rates) and T1 (the module's power sensor), here; and
//! in `rates/raise.rs` the target stages T2 to T5, which change a rate. This
//! file is the board; what may be asked, how the sensor is read and what its
//! readings mean is in
//! `smallaios_kernel::tegra234::{rates, raise, i2c, ina3221, power, stage}`.
//!
//! Nothing here runs, and nothing is printed, unless the file
//! `\gpu\stage.txt` beside the kernel names one stage. A kernel for the
//! board holds T0 and T1 only ([`IMAGE`]), and no rate is on any of its
//! lists: no line of that file can make it ask for a rate. T2 to T5 are held
//! by QEMU's test image alone, until the loads of the real board are wired to
//! them and the stages before are recorded.
//!
//! - T0 asks the power controller the questions of `rates::Read::ALL`, reads
//!   the working core's rate number and its two counters, and reads the two
//!   pin registers of the sensor's bus. The GPU's two unit masks follow in
//!   step 2 of the GPU, if `\gpu\step.txt` permits that step.
//! - T1 is offered because T0 is recorded as passed on the board
//!   ([`RECORDED`]). It reads the pins and ends if they are not set for the
//!   bus; asks for the bus controller's clock, and resets the controller as
//!   Linux's driver does; sets the controller up; and then reads the sensor
//!   at least four times a second for the rest of the boot, or until ten
//!   looks in a row have failed. It writes no register of the sensor and no
//!   pin register. Each leaving of the limits table and each return is told,
//!   with a limit to the number of lines (`power::Border`), and the minute of
//!   the GPU's step 9 gets a line with its looks.
//! - After a bus error in either, no answer and no step of the GPU runs in
//!   that boot.

#![cfg(all(feature = "orin-rates", not(feature = "contained"), target_os = "uefi"))]

#[cfg(all(feature = "cooling-test", not(feature = "rates-test")))]
compile_error!("`orin-rates` on QEMU needs `rates-test`: there is no such hardware there");

use core::cell::UnsafeCell;
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering::Relaxed};

use smallaios_kernel::tegra234::bpmp::{Error, Request};
use smallaios_kernel::tegra234::i2c::{self, Bus};
use smallaios_kernel::tegra234::ina3221::{self, Register};
use smallaios_kernel::tegra234::power::{
    Border, Look, News, Power, Silence, Tally, Verdict, Watch, GIVE_UP_AFTER, MOST_LEAVINGS_TOLD,
    STOP_MILLIAMPS, STOP_MILLIDEGREES, STOP_MILLIWATTS,
};
use smallaios_kernel::tegra234::rates::{self, CpuLimits, Read, Reply};
use smallaios_kernel::tegra234::stage::{self, Image, Stage, MAX_STAGE_FILE, TARGET_CPU_KHZ};

mod raise;
pub use raise::{after_gpu_steps, gpu_steps, raise_with, units_shown, work_ended};

use crate::cooling::{counter, frequency};
use crate::uefi::{Handle, Status, SystemTable};
use crate::{gicv3, gpu, heat, tick, uart};

#[cfg(feature = "rates-test")]
use crate::rates_test as hardware;
#[cfg(not(feature = "rates-test"))]
use board as hardware;

/// The lines that the repository records as passed on the board. A line
/// enters this list in the commit that records its board task (8.4 for T0, 9.5
/// for T1, 10.4 for T2), and only then is the stage after it offered, if the
/// image holds that one ([`Image::BOARD`]).
///
/// All of 2027-01-01, in `docs/benchmarks/granite-orin-speed.md`:
///
/// - `t0`: visit V1.
/// - `t1`: visit V2, its boot A, and its boot B as it was repeated within the
///   limits of owner decision 23. The first boot B missed the limits of then.
/// - `t2`: visit V3, and the cold start without a stage line after it.
const RECORDED: &[stage::Line] = &[
    stage::Line {
        stage: Stage::T0,
        mhz: None,
    },
    stage::Line {
        stage: Stage::T1,
        mhz: None,
    },
    stage::Line {
        stage: Stage::T2,
        mhz: None,
    },
];

/// What this image holds.
#[cfg(not(feature = "rates-test"))]
const IMAGE: Image<'static> = Image::BOARD;
#[cfg(feature = "rates-test")]
const IMAGE: Image<'static> = crate::rates_test::IMAGE;

/// The image that the stage file is judged by. QEMU's test image can be told
/// to judge it as a kernel for the board does.
fn offered_image() -> &'static Image<'static> {
    #[cfg(feature = "rates-test")]
    if crate::rates_test::judges_as_the_board() {
        return &Image::BOARD;
    }
    &IMAGE
}

/// Whether this image holds a stage that changes a rate, a number of units or
/// a number of cores. Without one the code of those stages is not called, and
/// the compiler leaves it out.
const RAISES: bool = {
    let mut raises = false;
    let mut i = 0;
    while i < IMAGE.stages.len() {
        raises |= IMAGE.stages[i].0.changes_a_rate();
        i += 1;
    }
    raises
};

/// Whether this image holds a stage that writes the CPU's rate register, and
/// one that sends the strap and raises the GPU's core clock. In an image
/// without them neither is done, and the compiler leaves their code out.
const SETS_CPU: bool = IMAGE.holds(Stage::T3) || IMAGE.holds(Stage::T5);
const SETS_GPU: bool = IMAGE.holds(Stage::T4) || IMAGE.holds(Stage::T5);

// The stages that a kernel for the board offers, by name, and with no list of
// rates. Whoever adds one must name it here in the same commit, on purpose, and
// only when its gate is open (task 10.4 for T2). One that is named only in
// `Image::BOARD`, or only here, does not build.
#[cfg(not(feature = "rates-test"))]
const _: () = assert!(IMAGE.offers_exactly(&[Stage::T0, Stage::T1, Stage::T2]));

/// An SError is masked in this kernel and cannot be taken, so one that an
/// access raised only stays pending at the CPU. Where the board's firmware
/// sends bus errors is not known: one that goes to the firmware is not seen.
const BUS_ERROR: &str =
    "a bus error (SError) is pending at the CPU, so no register is read or believed";

const NONE: u8 = 0;
const T0: u8 = 1;
const T1: u8 = 2;
const T2: u8 = 3;
const T3: u8 = 4;
const T4: u8 = 5;
const T5: u8 = 6;

/// The stage that the file names and that is offered.
static STAGE: AtomicU8 = AtomicU8::new(NONE);
/// The rate in MHz that the line names, or 0.
static MHZ: AtomicU32 = AtomicU32::new(0);
/// Set by a fall back or a stop: no answer and no launch runs in this boot.
static NO_MORE_WORK: AtomicBool = AtomicBool::new(false);
/// How often the sensor's bus controller was reset after a message that went
/// wrong.
static BUS_RESETS: AtomicU32 = AtomicU32::new(0);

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

fn recorded(line: stage::Line) -> bool {
    #[cfg(feature = "rates-test")]
    if crate::rates_test::recorded(line) {
        return true;
    }
    #[cfg(feature = "rates-test")]
    if crate::rates_test::forgets(line) {
        return false;
    }
    RECORDED.contains(&line)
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
    match stage::offer(line, offered_image(), recorded) {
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
                    Stage::T2 => T2,
                    Stage::T3 => T3,
                    Stage::T4 => T4,
                    Stage::T5 => T5,
                    // `stage::offer` refuses every other.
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
    matches!(STAGE.load(Relaxed), T0 | T4 | T5)
}

/// Whether an answer or a launch may still start in this boot.
pub fn may_work() -> bool {
    !NO_MORE_WORK.load(Relaxed)
}

/// A fall back or a stop: nothing new starts in this boot, and an answer or
/// the GPU's steps that are running end at their next boundary. The gate for
/// work closes as it does before a power-off, which nothing opens again: the
/// board now waits for its power to be cut. True the first time.
fn no_more_work() -> bool {
    let first = !NO_MORE_WORK.swap(true, Relaxed);
    if first {
        smallaios_kernel::work_gate::stop(smallaios_kernel::work_gate::Reason::PoweringOff);
        say(format_args!(
            "no work is accepted for the rest of this boot: the gate is closed as it is before a \
             power-off. If a GPU step is running that has changed the GPU, the board now switches \
             itself off; if not, it runs on until its power is cut"
        ));
    }
    first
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
        T0 => {
            read_first();
        }
        T1 => {
            say(format_args!(
                "stage t1: the module's power sensor is read; no register of it is written"
            ));
            match begin_sensor(Stage::T1) {
                Ok(sensor) => {
                    if !sensor.as_started {
                        say(format_args!(
                            "NOTE: the sensor is not set up as after power on: a look may show \
                             an old value, and its readings are no basis for a later stage"
                        ));
                    }
                    tell_limits(&sensor.watch);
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
        T2 if RAISES => raise::begin(Stage::T2, 0),
        T3 if SETS_CPU => raise::begin(Stage::T3, 0),
        T4 if SETS_GPU => raise::begin(Stage::T4, MHZ.load(Relaxed)),
        T5 if SETS_CPU && SETS_GPU => raise::begin(Stage::T5, 0),
        _ => return,
    }
    // Something on the chip's buses went wrong, and nobody knows what. The
    // GPU is not started on top of that.
    if hardware::bus_error() {
        no_more_work();
    }
    #[cfg(feature = "rates-test")]
    crate::rates_test::report();
}

/// The limits table of this boot, and how much is told of it.
fn tell_limits(watch: &Watch) {
    let limits = watch.limits();
    say(format_args!(
        "the limits table: above {} W or {} A, below {} V, {} or more, two failed looks in a row, \
         or none for half a second. STOP at {} W, {} A or {}",
        Milli(limits.milliwatts),
        Milli(limits.milliamps),
        Milli(limits.millivolts),
        Degrees(Some(limits.millidegrees)),
        Milli(STOP_MILLIWATTS),
        Milli(STOP_MILLIAMPS),
        Degrees(Some(STOP_MILLIDEGREES))
    ));
    say(format_args!(
        "told are the first {MOST_LEAVINGS_TOLD} times that the looks leave the table, each with \
         the return, and after that only a limit that was not passed before in this boot: {} lines \
         at most. Every time is counted",
        Border::MOST_LINES
    ));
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

/// What the answers of stage T0 mean for a stage that changes something.
#[derive(Default, Clone, Copy)]
struct Block {
    limits: Option<CpuLimits>,
    /// The working core's rate register, and where it is.
    register: Option<(u64, u32)>,
    /// Where its two counters are.
    counters: Option<u64>,
    /// The memory's table holds 2133 MHz.
    memory_offers_target: bool,
    /// The firmware knows message 83, and its command 2.
    knows_memory: bool,
    knows_floor: bool,
    /// The firmware knows message 68.
    knows_strap: bool,
}

/// Stage T0. Asks and reads; changes nothing.
fn read_first() -> Block {
    say(format_args!(
        "stage t0: questions and reads only, nothing is changed"
    ));
    say(format_args!(
        "before the first read of a register: bus error (SError) pending at the CPU: {}",
        yes(hardware::bus_error())
    ));
    let mut block = Block::default();
    for read in Read::ALL.into_iter().chain([Read::KNOWS_STRAP]) {
        let answer = heat::read_rates(read);
        if let Ok(reply) = &answer {
            match read {
                Read::CpuLimits(_) => block.limits = rates::cpu_limits(reply),
                Read::MemoryTable => {
                    block.memory_offers_target =
                        rates::memory_table(reply).is_some_and(|mut rows| {
                            rows.any(|(khz, _)| {
                                khz == smallaios_kernel::tegra234::raise::MEMORY_TARGET_KHZ
                            })
                        });
                }
                Read::MemoryCommand(rates::BWMGR_CALC_AND_SET) => block.knows_floor = true,
                Read::Knows(rates::MRQ_BWMGR_INT) => {
                    block.knows_memory = rates::knows(reply) == Ok(true);
                }
                Read::Knows(rates::MRQ_STRAP) => {
                    block.knows_strap = rates::knows(reply) == Ok(true);
                }
                _ => {}
            }
        }
        tell_answer(read, answer);
        breathe();
    }
    tell_cpu(&mut block);
    let _ = read_pins();
    if hardware::bus_error() {
        say(format_args!(
            "stage t0 ends: {BUS_ERROR}. The block is NOT complete"
        ));
        return Block::default();
    }
    say(format_args!(
        "stage t0: the block is complete but for the GPU's two masks of units, which step 2 of \
         the GPU reads if \\gpu\\step.txt permits it"
    ));
    block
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
        // The answer is what this side asked for earlier, and "may not
        // reflect the physical state" (`bpmp-abi.h`, the answer to "is
        // enabled"): so not "off".
        Read::IsEnabled(clock) => say(format_args!(
            "clock {clock} state: {}",
            if reply[0] != 0 {
                "on"
            } else {
                "not asked on by this side"
            }
        )),
        Read::Info(clock) => {
            let info = rates::clock_info(&reply);
            say(format_args!(
                "clock {clock} info: name {}, parent {}, {} parents, flags {:#x}; change of \
                 its rate or parent denied: {}; change of state denied: {}",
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
        // The question was taken. Whether the message is known is in the
        // answer's first word.
        Read::Knows(message) => match rates::knows(&reply) {
            Ok(true) => say(format_args!("message {message}: known")),
            Ok(false) => say(format_args!("message {message}: not known")),
            Err(status) => say(format_args!(
                "message {message}: the answer is status {status}, which is neither"
            )),
        },
    }
}

/// The cluster of the core that this code runs on, and its number in it.
fn this_core() -> (u32, u32) {
    let mpidr: u64;
    // SAFETY: reading this register has no side effects.
    unsafe {
        core::arch::asm!("mrs {}, mpidr_el1", out(reg) mpidr,
            options(nomem, nostack, preserves_flags))
    };
    #[cfg(feature = "rates-test")]
    let mpidr = crate::rates_test::mpidr(mpidr);
    rates::core_of(mpidr)
}

/// The working core's rate number and the rate that its two counters show.
fn tell_cpu(block: &mut Block) {
    let (cluster, core) = this_core();
    // The limits were asked for cluster 0. For a core of another cluster
    // they say nothing: its number is read and not turned into a rate.
    let limits = if rates::limits_are_for(cluster) {
        block.limits
    } else {
        say(format_args!(
            "CPU: the working core is in cluster {cluster}, and the limits were asked for cluster \
             {}: its rate is not computed from them",
            rates::CPU_CLUSTER
        ));
        None
    };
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
            block.register = Some((address, value));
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
    if measure_cpu(address).is_some() {
        block.counters = Some(address);
    }
}

/// The rate in kHz that a core's two counters show, told on serial. None if
/// they cannot be read or do not move.
fn measure_cpu(address: u64) -> Option<u32> {
    let first = match hardware::read64(address) {
        Ok(first) => first,
        Err(why) => {
            say(format_args!("CPU: counters not read: {why}"));
            return None;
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
    let khz = rates::cpu_khz(first, second);
    match khz {
        Some(khz) => say(format_args!("CPU: rate from its two counters: {khz} kHz")),
        None => say(format_args!(
            "CPU: the counters did not move far enough in 10 ms: {first:#x}, then {second:#x}"
        )),
    }
    khz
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
    silence: Silence,
    /// What to tell when the looks leave the limits table and return.
    border: Border,
    /// A stop was told already.
    stop_told: bool,
    /// While the GPU's minute of steady launches runs: its looks, and how
    /// often the table had been left before it.
    minute: Option<(Tally, u32)>,
    /// Its configuration is the one after power on: it measures without
    /// pause, so each look is a new measurement.
    as_started: bool,
}

impl Sensor {
    fn look(&mut self) -> Look {
        let power = ina3221::look(&mut self.bus);
        self.looks += 1;
        self.silence.look(power.is_some());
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
        let look = Look {
            power,
            millidegrees: heat::millidegrees(),
        };
        if let Some((tally, _)) = &mut self.minute {
            tally.look(&look, counter());
        }
        look
    }
}

/// For one user at a time, like the temperature sensor's slot.
struct Slot<T> {
    busy: AtomicBool,
    sensor: UnsafeCell<Option<T>>,
}

// SAFETY: `with` hands the contents to one caller at a time, and only the
// one working core calls.
unsafe impl<T> Sync for Slot<T> {}

impl<T> Slot<T> {
    const fn new() -> Self {
        Self {
            busy: AtomicBool::new(false),
            sensor: UnsafeCell::new(None),
        }
    }

    fn with<R>(&self, use_it: impl FnOnce(&mut Option<T>) -> R) -> Option<R> {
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

    fn put(&self, sensor: T) {
        let _ = self.with(|slot| *slot = Some(sensor));
    }
}

static SENSOR: Slot<Sensor> = Slot::new();

/// Where the shared interrupts begin (GICv3 architecture: 32 to 1019).
const FIRST_SHARED_IRQ: u32 = 32;

/// The reset of the sensor's bus controller, and nothing else: after a
/// message that went wrong. Not told on serial, as it may come with each look:
/// the sum is told beside an answer and when the sensor is given up.
pub(crate) fn reset_sensor_bus() -> bool {
    let done = heat::ask_for_power_sensor(Request::ResetModule(rates::RESET_I2C2)).is_ok();
    if done {
        BUS_RESETS.fetch_add(1, Relaxed);
    }
    done
}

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

/// Reach the sensor: pins, clock, reset, set-up, and its settings once. Its
/// looks are judged by the limits of this stage.
fn begin_sensor(stage: Stage) -> Result<Sensor, &'static str> {
    let limits = stage.limits().ok_or("there are no limits for this stage")?;
    read_pins()?;
    breathe();
    let state = Read::IsEnabled(rates::CLK_I2C2);
    tell_answer(state, heat::read_rates(state));
    // Asked for whatever that answer was: it is only what this side asked for
    // earlier, and no proof that the clock runs. A register of a controller
    // without its clock would be a bus error.
    ask_sensor_bus(
        "clock 49, of the sensor's bus controller, on",
        Request::ClockEnable(rates::CLK_I2C2),
    )?;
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
        say(format_args!(
            "the sensor is read at {} Hz at most",
            i2c::I2C_FASTEST_HZ
        ));
        return Err(
            "the bus controller's clock gives no bus, or one faster than that; the controller \
             is not touched",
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
    // Its interrupt is never used. UEFI's driver for the interrupt controller
    // switches every shared interrupt off when it ends; this makes sure.
    gicv3::disable_irq(FIRST_SHARED_IRQ + i2c::I2C2_SPI);
    // Two bit times, rounded up.
    let two_bits = (2 * frequency()).div_ceil(i2c::bus_hz(hz));
    let mut bus = Bus::new(hardware::i2c()?, frequency() / 100, two_bits);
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
    let mut watch = Watch::new(limits);
    watch.next_step(now);
    Ok(Sensor {
        bus,
        watch,
        last_look: now.wrapping_sub(frequency()),
        last_told: now.wrapping_sub(frequency()),
        highest: None,
        looks: 0,
        failed: 0,
        silence: Silence::new(),
        border: Border::new(),
        stop_told: false,
        minute: None,
        as_started: settings.is_as_started(),
    })
}

/// The looks of stage T1, five times a second where the kernel gets here that
/// often. From the temperature monitor's poll: the idle loop and every
/// operator boundary. Does nothing in a boot without the sensor.
pub(crate) fn poll() {
    // A stage that has changed a rate looks for itself, and acts on it.
    if raise::poll() {
        return;
    }
    let _ = SENSOR.with(|slot| {
        if let Some(sensor) = slot {
            look_and_tell(sensor);
            if hardware::bus_error() {
                say(format_args!(
                    "stage t1 ends: {BUS_ERROR}. The sensor is not read again in this boot"
                ));
                *slot = None;
                no_more_work();
            } else if sensor.silence.is_final() {
                say(format_args!(
                    "the sensor is not read again in this boot: {GIVE_UP_AFTER} looks in a row \
                     failed. Resets of its bus controller after a message that went wrong: {}",
                    BUS_RESETS.load(Relaxed)
                ));
                *slot = None;
            }
        }
    });
}

/// One look if a fifth of a second has passed, told once a second, and each
/// leaving of the limits table and return to it as [`Border`] says. For a boot
/// in which no rate is raised.
fn look_and_tell(sensor: &mut Sensor) {
    let now = counter();
    if now.wrapping_sub(sensor.last_look) < frequency() / stage::LOOKS_PER_SECOND {
        return;
    }
    sensor.last_look = now;
    let look = sensor.look();
    if now.wrapping_sub(sensor.last_told) >= frequency() {
        sensor.last_told = now;
        say(format_args!("VDD_IN: {}", Seen(look)));
    }
    let judged = sensor.watch.judge(look, now, frequency());
    let (news, ends) = sensor.border.look(&judged);
    // The work ends before anything else is said.
    if matches!(judged.verdict(), Verdict::Stop(_)) && (no_more_work() || !sensor.stop_told) {
        sensor.stop_told = true;
        say(format_args!(
            "STOP, {}: {}. No further answer or launch in this boot; the fan is at full speed. \
             Cut the power, unless the board has switched itself off",
            judged.stops,
            Seen(look)
        ));
    }
    // No rate is raised, so there is none to go back to: it is told, and the
    // stage is not within its limits.
    match news {
        Some(News::Left(passed)) => say(format_args!(
            "outside the limits table, {passed}: {}{}",
            Seen(look),
            // Once: a line takes its time, also during a GPU step.
            if sensor.border.leavings() == 1 {
                ". No rate is raised, so none is taken back; the stage is not within its limits"
            } else {
                ""
            }
        )),
        Some(News::Also(passed)) => say(format_args!(
            "still outside the limits table, now also {passed}: {}",
            Seen(look)
        )),
        Some(News::Back { passed, looks }) => say(format_args!(
            "within the limits table again after {looks} looks: {}. Passed in that time: {passed}",
            Seen(look)
        )),
        None => {}
    }
    if ends {
        say(format_args!(
            "the looks have left the limits table {} times: from here on that is counted, and told \
             only for a limit that was not passed before in this boot",
            sensor.border.leavings()
        ));
    }
}

/// A look, as serial shows it.
struct Seen(Look);

impl fmt::Display for Seen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}; {}",
            Shown(self.0.power),
            Degrees(self.0.millidegrees)
        )
    }
}

/// The GPU's minute of steady launches begins or has ended: its looks are
/// counted, and told at its end. Says nothing in a boot without a stage.
pub(crate) fn minute(begins: bool) {
    if STAGE.load(Relaxed) == NONE {
        return;
    }
    let change = |sensor: &mut Sensor| {
        if begins {
            let tally = Tally::new(sensor.watch.limits(), counter());
            sensor.minute = Some((tally, sensor.border.leavings()));
        } else if let Some((tally, before)) = sensor.minute.take() {
            tell_minute(tally, sensor.border.leavings() - before);
        }
    };
    let reached = raise::with_sensor(change)
        .or_else(|| SENSOR.with(|slot| slot.as_mut().map(change)).flatten());
    if reached.is_none() && !begins {
        say(format_args!(
            "power in the minute: not measured, or not to its end"
        ));
    }
}

fn tell_minute(mut tally: Tally, leavings: u32) {
    let second = frequency().max(1);
    let ms = (tally.end(counter()) * 1000 / second).max(1);
    let tenths = u64::from(tally.looks()) * 10_000 / ms;
    let limits = tally.limits();
    // In the order of `Tally::ROWS`.
    let [power, current, voltage, heat] = tally.above();
    say(format_args!(
        "power in the minute: {} looks in {ms} ms, {}.{} a second, {} of them failed, the longest \
         gap {} ms. VDD_IN {} W in the mean, at most {}. Looks above {} W: {power}, above {} A: \
         {current}, below {} V: {voltage}, at {} or more: {heat}. The limits table was left \
         {leavings} times",
        tally.looks(),
        tenths / 10,
        tenths % 10,
        tally.failed(),
        tally.longest_gap() * 1000 / second,
        Milli(tally.mean_milliwatts().unwrap_or(0)),
        Shown(tally.highest()),
        Milli(limits.milliwatts),
        Milli(limits.milliamps),
        Milli(limits.millivolts),
        Degrees(Some(limits.millidegrees))
    ));
}

/// Beside an answer: the module's input since the answer before. Says
/// nothing in a boot without a stage.
#[cfg(feature = "llm")]
pub(crate) fn say_power() {
    if STAGE.load(Relaxed) == NONE {
        return;
    }
    // A stage that holds a rate keeps the time between looks itself, and
    // falls back if one comes late.
    let raised = raise::with_sensor(|sensor| tell_power(sensor, false));
    let told = raised.or_else(|| {
        SENSOR
            .with(|slot| slot.as_mut().map(|sensor| tell_power(sensor, true)))
            .flatten()
    });
    if told.is_none() {
        say(format_args!("power: not measured"));
    }
}

#[cfg(feature = "llm")]
fn tell_power(sensor: &mut Sensor, with_gap: bool) {
    /// The gap in milliseconds, and how often the limits table was left.
    struct Gap(Option<(u64, u32)>);
    impl fmt::Display for Gap {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self.0 {
                Some((ms, leavings)) => write!(
                    f,
                    ", the longest gap {ms} ms, {} resets of the bus controller so far, the limits \
                     table left {leavings} times",
                    BUS_RESETS.load(Relaxed)
                ),
                None => Ok(()),
            }
        }
    }
    let gap = with_gap.then(|| {
        let ms = sensor.watch.longest_gap() * 1000 / frequency().max(1);
        (ms, sensor.border.leavings())
    });
    say(format_args!(
        "power: VDD_IN at most {}, in {} looks of which {} failed{}",
        Shown(sensor.highest),
        sensor.looks,
        sensor.failed,
        Gap(gap)
    ));
    sensor.highest = None;
    sensor.looks = 0;
    sensor.failed = 0;
}

/// The board's registers.
#[cfg(not(feature = "rates-test"))]
mod board {
    use smallaios_kernel::tegra234::i2c::{Registers, I2C2_BASE};

    use super::{BUS_ERROR, SETS_CPU};
    use crate::cooling::counter;
    use crate::{interrupts, one_page, platform};

    /// A device page in use, to map others like it.
    const LIKE: u64 = platform::UART_BASE as u64;

    /// Make sure the page of a register is mapped as device memory. Nothing
    /// is touched with a bus error pending.
    fn reach(address: u64) -> Result<(), &'static str> {
        if bus_error() {
            return Err(BUS_ERROR);
        }
        // SAFETY: every caller passes the address of a device register of
        // this chip, the serial port is in use, and the kernel runs on
        // UEFI's tables, mapped one to one. Only the one working core calls.
        unsafe { one_page::map_one_more(address & !0xFFF, LIKE) }.map(drop)
    }

    fn finish() {
        // SAFETY: a barrier has no other effect.
        unsafe { core::arch::asm!("dsb sy", "isb", options(nostack, preserves_flags)) };
    }

    /// Whether an SError is pending, after every access so far has ended.
    pub fn bus_error() -> bool {
        finish();
        interrupts::pending_at_cpu() & interrupts::ISR_EL1_SERROR != 0
    }

    /// A value just read, unless its read raised a bus error.
    fn believed<T>(value: T) -> Result<T, &'static str> {
        if bus_error() {
            Err(BUS_ERROR)
        } else {
            Ok(value)
        }
    }

    /// Read a 32-bit register of the CPU's block or of the pins.
    pub fn read32(address: u64) -> Result<u32, &'static str> {
        reach(address)?;
        // SAFETY: mapped as device memory just now; reading these registers
        // changes nothing (sources.md, "Reading stage and power sensor").
        let value = unsafe { core::ptr::read_volatile(address as *const u32) };
        believed(value)
    }

    /// Read a core's two counters with one access, as Linux does.
    pub fn read64(address: u64) -> Result<u64, &'static str> {
        reach(address)?;
        // SAFETY: as above.
        let value = unsafe { core::ptr::read_volatile(address as *const u64) };
        believed(value)
    }

    /// Write a core's rate register. Only `raise::Cpu` calls, with a value
    /// of `CpuPlan`. In an image without a stage that sets the CPU's rate
    /// there is no such write at all.
    pub fn write32(address: u64, value: u32) -> Result<(), &'static str> {
        if !SETS_CPU {
            return Err("this kernel holds no stage that writes it");
        }
        reach(address)?;
        // SAFETY: mapped as device memory just now; the register and the
        // value are those of sources.md, "Target stages".
        unsafe { core::ptr::write_volatile(address as *mut u32, value) };
        believed(())
    }

    /// Only QEMU has a load that is none. On the board T2's is the GPU's
    /// launches, see `raise::raise_with`, and the other stages have none yet.
    pub const HAS_STAND_IN_LOAD: bool = false;

    pub fn load() -> Result<(), &'static str> {
        Err("no load is wired to this stage of the board yet")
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
        fn reset(&mut self) -> bool {
            super::reset_sensor_bus()
        }
        fn fault(&mut self) -> bool {
            bus_error()
        }
    }
}
