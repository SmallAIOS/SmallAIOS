// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! TEST BUILDS ON QEMU ONLY. Stands in for what the stages of `rates.rs`
//! read and change: more answers of the power controller, the CPU's rate
//! registers, the pins and the bus controller with the module's power sensor
//! behind it. It is told what goes wrong by the flags of `cooling_test.rs`:
//!
//! | Flag | Effect |
//! |---|---|
//! | `rate-trace` | every request that reaches the power controller is printed word for word, the temperature's apart |
//! | `rate-old-firmware` | the firmware knows neither message 68 nor 83, and has no memory table |
//! | `rate-no-floor` | message 83 has no command 2 |
//! | `image-reads` | the stage file is judged as a kernel for the board judges it: by what it holds (`Image::BOARD`) |
//! | `rate-recorded-t3`, `-t4`, `-t4-408`, `-t4-612`, `rate-recorded-all` | as if the repository recorded that line of the stage file, or every line, as passed on the board. `t0` to `t2` need none: the repository does record them (`RECORDED` in `rates.rs`) |
//! | `rate-forget-t1`, `-t2` | as if it did not record that stage |
//! | `pins-unset` | the data line's pin has its output off |
//! | `i2c-clock-off`, `i2c-clock-fast` | the bus controller's clock is off at first; it runs at 800 MHz |
//! | `i2c-clock-refuse`, `i2c-clock-silent` | the request to switch that clock on is refused; it is never answered |
//! | `bus-error-before`, `bus-error-pins`, `bus-error-look-1`, `bus-error-looks` | a bus error is pending at the CPU from the start; from the read of the clock line's pin on; from the first look at the sensor on; once the sensor was read a few times |
//! | `bus-error-work` | the same once the stage has begun and the boot's work was under way for a while: from check number 300 for a bus error on |
//! | `ina-absent-looks` | nobody answers at the sensor's address any more once the sensor was read a few times |
//! | `ina-config` | the sensor's configuration is not the one after power on |
//! | `ina-absent`, `ina-busy`, `ina-lost`, `ina-deaf`, `ina-empty` | nobody answers at the sensor's address; a message never ends; the bus is somebody else's; the controller never takes its set-up; a read ends without data |
//! | `power=MV/MA` | what the module's input shows, in mV and mA; without it 5064 and 1016 |
//! | `heat=T` | the chip's temperature in thousandths of a degree |
//!
//! In a boot that goes on to the GPU's step 9 (`scripts/test-orin-gpu.sh`
//! with `STAGES=1`), from the first of that step's matrix products on:
//!
//! | Flag | Effect |
//! |---|---|
//! | `ina-busy-late` | no message to the sensor ends any more |
//! | `power-late=MV/MA` | what the module's input shows |
//! | `power-waves=MV/MA`, `power-flips=MV/MA` | the same, but only for one second of every three; for every other look |
//! | `bus-error-late` | a bus error is pending at the CPU |
//!
//! While a stage has something raised (the memory's floor held, the CPU's
//! rate number changed, or the GPU's core clock above 306 MHz):
//!
//! | Flag | Effect |
//! |---|---|
//! | `power-raised=MV/MA`, `heat-raised=T` | the module's input; the chip's temperature in thousandths of a degree |
//! | `ina-absent-raised` | the sensor stops answering |
//! | `load-wrong` | a result of the load is wrong; with the GPU's launches as the load, one row of a product |
//! | `power-at-work=MV/MA` | the module's input from the moment the stage has raised its rates and the boot goes on with its work |
//! | `power-at-end=MV/MA` | the module's input once the boot's work is over and the rates are still raised |
//!
//! The memory (stage T2):
//!
//! | Flag | Effect |
//! |---|---|
//! | `memory-no-target` | the table has no 2133 MHz |
//! | `memory-moves` | the memory is at 665.6 MHz before the stage, by the power controller's own choice |
//! | `floor-refuse`, `floor-other`, `floor-not-held` | the floor is refused; it is answered with 665.6 MHz; it is answered with 2133 MHz and the memory then reads 665.6 MHz |
//! | `floor-later=KHZ` | from 1.5 s after the floor was taken on, the memory reads this |
//! | `floor-at-work=KHZ` | the same, from the moment the boot goes on with its work |
//! | `floor-kept` | a floor of nothing is answered as it should be, and the floor stays |
//! | `floor-slow` | the memory still reads 2133 MHz for 2.5 s after the floor is gone |
//! | `memory-climbs` | in the load before the floor the memory goes to 2133 MHz by itself |
//! | `floor-back-silent` | the request that takes the floor back is never answered |
//! | `floor-silent` | the floor is held, and its request is never answered |
//! | `floor-late` | the floor is held, and the power controller does nothing else for half as long again as the kernel waits for an answer |
//!
//! The CPU (stage T3):
//!
//! | Flag | Effect |
//! |---|---|
//! | `cpu-narrow`, `cpu-odd` | the firmware's highest rate number is 105; its reference is 38 MHz, with which no number gives 1420.8 MHz |
//! | `cpu-fast`, `cpu-wide` | the boot left the number 117, which is 1497.6 MHz; the register holds a bit above the number |
//! | `cpu-stuck`, `cpu-slow` | the register does not take a write; it does, and the counters go on as before |
//! | `cpu-second-core` | as if a second core started once the first is at the target |
//! | `cpu-counters=N` | once a number was written, the counters run at N thousandths of what the number gives |
//! | `cpu-other-cluster` | the working core says that it is in cluster 1 |
//!
//! A core's counters follow a written number only 300 µs later, as Linux
//! allows the real ones to.
//!
//! The GPU (stage T4):
//!
//! | Flag | Effect |
//! |---|---|
//! | `gpu-power-off` | the GPU's power domain reads "off" until its power is asked for; without it it reads "on" from the start, as the board's, and the strap is not sent |
//! | `gpu-power-on-later` | with `gpu-power-off`: "off" is the answer to the first question only |
//! | `strap-refuse`, `strap-unknown` | the strap is answered with "not permitted"; with "not known" |
//! | `strap-ignored`, `strap-one` | the strap is taken and the GPU shows four TPCs all the same; it shows three |
//! | `rate-round-up`, `rate-round-up-612` | 408 MHz is not offered: "round rate" answers 612 MHz; 612 MHz is not offered: it answers 918 MHz |
//! | `rate-refuse`, `rate-refuse-612` | a rate above 306 MHz is refused; only 612 MHz is |
//! | `rate-other`, `rate-read-other` | 400 MHz is set and reported instead; the rate read afterwards is 6 MHz lower |
//! | `rate-back-silent` | the request to go back to 306 MHz is never answered |
//! | `power-gpu-raised=MV/MA` | the module's input while the GPU's core clock is above 306 MHz |
//!
//! The strap is checked word for word: one command, one id, one value. A
//! strap that came after the GPU's power was asked for would be answered with
//! an error and a line that begins `[test] ERROR`.

#![cfg(all(feature = "rates-test", target_os = "uefi"))]

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

use smallaios_kernel::sched::timer::read_cntfrq;
use smallaios_kernel::tegra234::i2c::stand_in::{Mood, StandIn};
use smallaios_kernel::tegra234::i2c::{Registers, PIN_I2C2_SCL, PIN_I2C2_SDA};
use smallaios_kernel::tegra234::rates::{CCPLEX_BASE, REPLY_WORDS};
use smallaios_kernel::tegra234::stage::{Image, Line};

use crate::cooling_test::{has, has_parts, value_of};
use crate::{interrupts, uart};

/// The stages that read, and the target stages as far as they are built.
pub const IMAGE: Image<'static> = Image::TARGET;
/// The load after each step: long enough for a few looks.
pub const LOAD_SECONDS: u64 = 3;

const FIRST_HZ: u64 = 306_000_000;
const MEMORY_HZ: u64 = 2_133_000_000;
const MEMORY_OTHER_HZ: u64 = 665_600_000;
/// The GPC clock's rate once a stage has begun to change it.
static GPC_HZ: AtomicU64 = AtomicU64::new(FIRST_HZ);
static GPC: AtomicBool = AtomicBool::new(false);
/// Whether the memory's floor is held, and whether the strap was taken.
static FLOOR: AtomicBool = AtomicBool::new(false);
static STRAP: AtomicBool = AtomicBool::new(false);
static WORK: AtomicBool = AtomicBool::new(false);
static WORK_OVER: AtomicBool = AtomicBool::new(false);
/// Whether the stage file names a stage that is offered. Without one the
/// power controller's stand-in answers as it does in an image without the
/// stages.
static STAGE: AtomicBool = AtomicBool::new(false);
static I2C_ASKED_ON: AtomicBool = AtomicBool::new(false);

/// Whether a bus error is pending at the CPU, as the flags say.
static BUS_ERROR: AtomicBool = AtomicBool::new(false);

/// Whether the stage has begun, and how often a bus error was looked for
/// since.
static BEGUN: AtomicBool = AtomicBool::new(false);
static CHECKS: AtomicUsize = AtomicUsize::new(0);
/// In the middle of the tiny model's answer, and before the GPU's first step
/// has ended.
const A_WHILE: usize = 300;

pub fn bus_error() -> bool {
    let checks = if BEGUN.load(Relaxed) {
        CHECKS.fetch_add(1, Relaxed)
    } else {
        0
    };
    BUS_ERROR.load(Relaxed)
        || (has("bus-error-work") && checks >= A_WHILE)
        || (has("bus-error-late") && late())
        || has("bus-error-before")
        || (has("bus-error-look-1") && names() > NAMES_BEFORE_LOOKS)
        || (has("bus-error-looks") && names() > A_FEW_LOOKS)
}

/// How many registers of the sensor were named before the first look: three
/// settings and six values.
const NAMES_BEFORE_LOOKS: usize = 9;
/// Two looks further, with two registers each, and one register.
const A_FEW_LOOKS: usize = 14;

/// How often a register of the sensor was named so far.
fn names() -> usize {
    // SAFETY: as for `Sync` of `Controller`; read only.
    unsafe { (*CONTROLLER.0.get()).names }
}

pub fn recorded(line: Line) -> bool {
    has("rate-recorded-all")
        || match line.mhz {
            None => has_parts("rate-recorded-", line.stage.name()),
            Some(408) => has_parts("rate-recorded-", "t4-408"),
            Some(612) => has_parts("rate-recorded-", "t4-612"),
            Some(_) => false,
        }
}

pub fn forgets(line: Line) -> bool {
    line.mhz.is_none() && has_parts("rate-forget-", line.stage.name())
}

pub fn judges_as_the_board() -> bool {
    has("image-reads")
}

pub fn stage_named() {
    STAGE.store(true, Relaxed);
}

/// The stage begins with the GPU's core clock: from here on this stand-in
/// answers for its rate.
pub fn gpc_begins() {
    GPC.store(true, Relaxed);
}

/// The stage has raised what it raises, and the boot's work begins.
pub fn work_begins() {
    WORK.store(true, Relaxed);
}

/// The boot's work is over, and the stage is about to take its rates back.
pub fn work_ends() {
    WORK_OVER.store(true, Relaxed);
}

pub fn second_core_starts() -> bool {
    has("cpu-second-core")
}

/// The mask of TPCs that the GPU shows as switched off.
pub fn tpcs_off() -> u32 {
    match STRAP.load(Relaxed) {
        true if has("strap-ignored") => 0,
        true if has("strap-one") => 0x8,
        true => 0xC,
        false => 0,
    }
}

fn raised() -> bool {
    FLOOR.load(Relaxed)
        || CPU_N[0].load(Relaxed) != 0
        || (GPC.load(Relaxed) && GPC_HZ.load(Relaxed) > FIRST_HZ)
}

/// Whether the stage file names a stage that is offered.
pub fn is_staged() -> bool {
    STAGE.load(Relaxed)
}

/// A boot without the GPU's steps has this load, which takes only time.
pub const HAS_STAND_IN_LOAD: bool = true;

/// When the floor was taken and when it went, for what the memory then reads.
static FLOOR_AT: AtomicU64 = AtomicU64::new(0);
static FLOOR_GONE_AT: AtomicU64 = AtomicU64::new(0);
/// How often the temperature was asked for while the floor was held.
static HEAT_ASKED: AtomicU32 = AtomicU32::new(0);
/// A load has begun.
static LOADED: AtomicBool = AtomicBool::new(false);

fn khz_of(flag: &str) -> Option<u64> {
    Some(value_of(flag)?.parse::<u64>().ok()? * 1000)
}

/// Milliseconds since this moment.
fn since(moment: &AtomicU64) -> u64 {
    interrupts::vcounter().wrapping_sub(moment.load(Relaxed)) * 1000 / read_cntfrq()
}

/// The memory's rate, where a stage has something to do with it.
fn memory_hz() -> Option<u64> {
    if FLOOR.load(Relaxed) {
        let later = khz_of("floor-later=").filter(|_| since(&FLOOR_AT) >= 1500);
        let at_work = khz_of("floor-at-work=").filter(|_| WORK.load(Relaxed));
        let other = has("floor-not-held").then_some(MEMORY_OTHER_HZ);
        return Some(later.or(at_work).or(other).unwrap_or(MEMORY_HZ));
    }
    let gone = FLOOR_GONE_AT.load(Relaxed) != 0;
    let on_its_way = gone && has("floor-slow") && since(&FLOOR_GONE_AT) < 2500;
    let climbs = !gone && has("memory-climbs") && LOADED.load(Relaxed);
    if on_its_way || climbs {
        Some(MEMORY_HZ)
    } else if has("memory-moves") {
        Some(MEMORY_OTHER_HZ)
    } else {
        None
    }
}

/// The floor is taken, or given back. Says how closely the temperature was
/// looked at in between.
fn floor_changes(held: bool) {
    let was = FLOOR.swap(held, Relaxed);
    let now = interrupts::vcounter();
    if held && !was {
        FLOOR_AT.store(now, Relaxed);
        HEAT_ASKED.store(0, Relaxed);
    } else if was && !held {
        FLOOR_GONE_AT.store(now, Relaxed);
        uart::puts("[test] under the floor the temperature was asked for ");
        uart::put_dec(u64::from(HEAT_ASKED.load(Relaxed)));
        uart::puts(" times in ");
        uart::put_dec(since(&FLOOR_AT));
        uart::puts(" ms\n");
    }
}

/// A piece of load. Its result is wrong if a flag says so.
pub fn load() -> Result<(), &'static str> {
    LOADED.store(true, Relaxed);
    if raised() && has("load-wrong") {
        return Err("a compared result differs, as the test asked");
    }
    Ok(())
}

/// The rate number that the boot left in every core: 75, which is 960 MHz
/// with the limits below, or 117 for 1497.6 MHz.
fn boot_n() -> u32 {
    if has("cpu-fast") {
        117
    } else {
        75
    }
}

/// What was written to each core's rate register, or 0 for nothing yet.
static CPU_N: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
/// The number before the last write, and the counter at that write: the
/// counters follow a write only [`SETTLE_MICROSECONDS`] later.
static CPU_N_BEFORE: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
static CPU_WRITTEN_AT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static CPU_WRITTEN: [AtomicBool; 4] = [const { AtomicBool::new(false) }; 4];
const SETTLE_MICROSECONDS: u64 = 300;

/// The working core's `MPIDR_EL1`, as the test wants it seen.
pub fn mpidr(real: u64) -> u64 {
    if has("cpu-other-cluster") {
        real | 1 << 16
    } else {
        real
    }
}

fn core_n(core: usize) -> u32 {
    match CPU_N[core].load(Relaxed) {
        0 => boot_n(),
        written => written,
    }
}

/// Which core's register this is.
fn core_at(address: u64, first: u64) -> Option<usize> {
    let offset = address.checked_sub(CCPLEX_BASE + first)?;
    (offset % 8 == 0 && offset < 32).then_some((offset / 8) as usize)
}

pub fn read32(address: u64) -> Result<u32, &'static str> {
    const WHY: &str = "a bus error, as the test asked";
    if address == PIN_I2C2_SCL && has("bus-error-pins") {
        BUS_ERROR.store(true, Relaxed);
    }
    if bus_error() {
        return Err(WHY);
    }
    if let Some(core) = core_at(address, 0x2000) {
        let wide = if has("cpu-wide") { 1 << 9 } else { 0 };
        return Ok(core_n(core) | wide);
    }
    match address {
        PIN_I2C2_SCL => Ok(0x440),
        PIN_I2C2_SDA if has("pins-unset") => Ok(0x450),
        PIN_I2C2_SDA => Ok(0x440),
        _ => Err("the stand-in has no such register"),
    }
}

pub fn write32(address: u64, value: u32) -> Result<(), &'static str> {
    let Some(core) = core_at(address, 0x2000) else {
        uart::puts("[test] ERROR: a write to a register that is no core's rate register\n");
        return Err("the stand-in has no such register");
    };
    uart::puts("[test] CPU core ");
    uart::put_dec(core as u64);
    uart::puts(" rate register <- ");
    uart::put_dec(u64::from(value));
    uart::puts("\n");
    if !has("cpu-stuck") {
        CPU_N_BEFORE[core].store(core_n(core), Relaxed);
        CPU_WRITTEN_AT[core].store(interrupts::vcounter(), Relaxed);
        CPU_WRITTEN[core].store(true, Relaxed);
        // The boot's own number again counts as nothing written.
        CPU_N[core].store(if value == boot_n() { 0 } else { value }, Relaxed);
    }
    Ok(())
}

/// A core's two counters: 408 MHz above, the core's clock below. The clock
/// is what the rate number gives: 12.8 MHz for each.
pub fn read64(address: u64) -> Result<u64, &'static str> {
    let Some(core) = core_at(address, 0x39000) else {
        return Err("the stand-in has no such register");
    };
    let since = interrupts::vcounter().wrapping_sub(CPU_WRITTEN_AT[core].load(Relaxed));
    let settled = !CPU_WRITTEN[core].load(Relaxed)
        || since >= read_cntfrq() * SETTLE_MICROSECONDS / 1_000_000;
    let n = if has("cpu-slow") {
        boot_n()
    } else if settled {
        core_n(core)
    } else {
        CPU_N_BEFORE[core].load(Relaxed)
    };
    // `cpu-counters=N`: once a number was written, the counters run at N
    // thousandths of what the number gives.
    let permille = match value_of("cpu-counters=").and_then(|text| text.parse::<u128>().ok()) {
        Some(permille) if CPU_N[core].load(Relaxed) != 0 => permille,
        _ => 1000,
    };
    let (now, second) = (
        u128::from(interrupts::vcounter()),
        u128::from(read_cntfrq()),
    );
    let reference = (now * 408_000_000 / second) as u32;
    let clock = (now * u128::from(n) * 12_800_000 * permille / 1000 / second) as u32;
    Ok(u64::from(reference) << 32 | u64::from(clock))
}

struct Controller(UnsafeCell<StandIn>);

// SAFETY: only the one working core uses it, and never from an interrupt.
unsafe impl Sync for Controller {}

static CONTROLLER: Controller = Controller(UnsafeCell::new(StandIn::new()));

/// `MV/MA`.
fn input(text: &str) -> Option<(u32, u32)> {
    let (millivolts, milliamps) = text.split_once('/')?;
    Some((millivolts.parse().ok()?, milliamps.parse().ok()?))
}

/// Another answer with each look. Looks are a fifth of a second apart, and the
/// accesses of one look are not.
fn in_every_other_look() -> bool {
    static LAST: AtomicU64 = AtomicU64::new(0);
    static OTHER: AtomicBool = AtomicBool::new(false);
    let now = interrupts::vcounter();
    if now.wrapping_sub(LAST.swap(now, Relaxed)) > read_cntfrq() / 10 {
        OTHER.fetch_xor(true, Relaxed);
    }
    OTHER.load(Relaxed)
}

fn controller() -> &'static mut StandIn {
    let silent = has("ina-absent-looks") && names() > A_FEW_LOOKS;
    // SAFETY: as for `Sync` above; no reference outlives a call of `I2c`.
    let stand_in = unsafe { &mut *CONTROLLER.0.get() };
    stand_in.mood = if has("ina-absent") || silent || (raised() && has("ina-absent-raised")) {
        Mood::Absent
    } else if has("ina-busy") || (late() && has("ina-busy-late")) {
        Mood::Busy
    } else if has("ina-lost") {
        Mood::Lost
    } else if has("ina-deaf") {
        Mood::Deaf
    } else if has("ina-empty") {
        Mood::Empty
    } else {
        Mood::Normal
    };
    let at_work = if raised() && WORK.load(Relaxed) {
        value_of("power-at-work=")
    } else {
        None
    };
    let gpc = if GPC.load(Relaxed) && GPC_HZ.load(Relaxed) > FIRST_HZ {
        value_of("power-gpu-raised=")
    } else {
        None
    };
    let at_end = if raised() && WORK_OVER.load(Relaxed) {
        value_of("power-at-end=")
    } else {
        None
    };
    let raised = if raised() {
        at_end.or(at_work).or(gpc).or(value_of("power-raised="))
    } else {
        None
    };
    let late = if late() {
        let in_wave = (interrupts::vcounter() / read_cntfrq()).is_multiple_of(3);
        value_of("power-late=")
            .or(value_of("power-waves=").filter(|_| in_wave))
            .or(value_of("power-flips=").filter(|_| in_every_other_look()))
    } else {
        None
    };
    if has("ina-config") {
        stand_in.sensor[0] = 0x7327;
    }
    let (millivolts, milliamps) = raised
        .or(late)
        .or(value_of("power="))
        .and_then(input)
        .unwrap_or((5064, 1016));
    stand_in.set_input(millivolts, milliamps);
    stand_in
}

pub struct I2c(());

pub fn i2c() -> Result<I2c, &'static str> {
    uart::puts("[test] A stand-in answers for the bus controller and the power sensor\n");
    Ok(I2c(()))
}

impl Registers for I2c {
    fn read(&mut self, offset: u32) -> u32 {
        controller().read(offset)
    }
    fn write(&mut self, offset: u32, value: u32) {
        controller().write(offset, value);
    }
    /// The real time, as on the board: a wait for a sensor that does not
    /// answer takes what it takes there.
    fn now(&mut self) -> u64 {
        interrupts::vcounter()
    }
    fn reset(&mut self) -> bool {
        crate::rates::reset_sensor_bus() && controller().reset()
    }
    fn fault(&mut self) -> bool {
        bus_error()
    }
}

/// Whether the GPU is at its matrix products.
fn late() -> bool {
    crate::gpu_test_launch::matrix_begun()
}

/// What the stand-in saw of the sensor so far. The stage has begun.
pub fn report() {
    BEGUN.store(true, Relaxed);
    let stand_in = controller();
    uart::puts("[test] sensor registers named:");
    let mut seen = 0u16;
    for &register in &stand_in.named[..stand_in.names.min(stand_in.named.len())] {
        if seen & 1 << (register & 15) == 0 {
            seen |= 1 << (register & 15);
            uart::puts(" ");
            uart::put_dec(u64::from(register));
        }
    }
    uart::puts("; one written: ");
    uart::puts(if stand_in.wrote_sensor { "YES" } else { "no" });
    uart::puts("; register 15 read: ");
    uart::puts(if stand_in.cleared_flags { "YES" } else { "no" });
    uart::puts("; writes to the controller: ");
    uart::put_dec(stand_in.written as u64);
    uart::puts("\n");
}

/// An answer: the error number and all words of data.
pub type Answer = (i32, [u32; REPLY_WORDS]);

fn trace(number: u32, word: &dyn Fn(usize) -> u32) {
    let command = word(2) >> 24;
    let words = match number {
        22 if matches!(command, 2 | 3) => 4,
        83 if word(2) == 2 => 6,
        66 | 68 => 3,
        20 | 27 | 83 => 2,
        31 | 84 => 0,
        _ => 1,
    };
    uart::puts("[test] bpmp <- ");
    uart::put_dec(u64::from(number));
    uart::puts(":");
    for i in 0..words {
        uart::puts(" 0x");
        uart::put_hex(u64::from(word(2 + i)));
    }
    uart::puts("\n");
}

fn set_bytes(data: &mut [u32; REPLY_WORDS], at: usize, bytes: &[u8]) {
    for (i, byte) in bytes.iter().enumerate() {
        data[(at + i) / 4] |= u32::from(*byte) << (8 * ((at + i) % 4));
    }
}

fn set_hz(data: &mut [u32; REPLY_WORDS], hz: u64) {
    data[0] = hz as u32;
    data[1] = (hz >> 32) as u32;
}

/// Until when the power controller is at work and hears nobody, or 0.
static BUSY_UNTIL: AtomicU64 = AtomicU64::new(0);

fn floor_without_an_answer() {
    floor_changes(true);
    uart::puts("[test] memory floor now held, and nobody is told\n");
}

/// Whether the power controller still works at a request that takes long.
pub fn is_busy() -> bool {
    interrupts::vcounter() < BUSY_UNTIL.load(Relaxed)
}

/// Whether this request takes longer than the kernel waits. It is done all the
/// same, and the kernel has given the channel up by the time of its answer.
pub fn takes_long(word: &dyn Fn(usize) -> u32) -> bool {
    let is_floor = word(0) == 83 && word(2) == 2 && word(6) != 0;
    if !is_floor || !has("floor-late") || BUSY_UNTIL.load(Relaxed) != 0 {
        return false;
    }
    BUSY_UNTIL.store(
        interrupts::vcounter() + crate::cooling::bpmp_limit() * 3 / 2,
        Relaxed,
    );
    floor_without_an_answer();
    true
}

/// What the power controller answers. `None`: not ours, somebody else
/// answers. `Some(None)`: taken, and never answered.
pub fn answer(word: &dyn Fn(usize) -> u32) -> Option<Option<Answer>> {
    let (number, first, second) = (word(0), word(2), word(3));
    let (command, clock) = (first >> 24, first & 0xFF_FFFF);
    let temperature = number == 27 && first == 1;
    if temperature {
        HEAT_ASKED.fetch_add(1, Relaxed);
    }
    if has("rate-trace") && number != 0 && !temperature {
        trace(number, word);
    }
    if !STAGE.load(Relaxed) {
        return None;
    }
    let asked = u64::from(word(5)) << 32 | u64::from(word(4));
    let old = has("rate-old-firmware");
    let mut data = [0; REPLY_WORDS];
    let error = match (number, command, clock) {
        (22, 14, 41 | 304 | 31) => {
            let (flags, parent, parents, name): (u32, u32, u8, &[u8]) = match clock {
                41 => (0, 102, 2, b"gpc0clk"),
                304 => (0, 102, 3, b"gpusysclk"),
                _ => (1 << 30 | 1 << 31, 15, 1, b"emc"),
            };
            data[0] = flags;
            data[1] = parent;
            set_bytes(&mut data, 72, &[parents]);
            set_bytes(&mut data, 73, name);
            0
        }
        (22, 16, 41) => {
            set_hz(&mut data, FIRST_HZ);
            0
        }
        (22, 16, 31) => {
            set_hz(&mut data, 204_000_000);
            0
        }
        (22, 1, 49) => {
            set_hz(
                &mut data,
                if has("i2c-clock-fast") {
                    800_000_000
                } else {
                    136_000_000
                },
            );
            0
        }
        (22, 6, 49) => {
            data[0] = u32::from(!has("i2c-clock-off") || I2C_ASKED_ON.load(Relaxed));
            0
        }
        (22, 7, 49) if has("i2c-clock-refuse") => -22,
        (22, 7, 49) if has("i2c-clock-silent") => return Some(None),
        (22, 7, 49) => {
            I2C_ASKED_ON.store(true, Relaxed);
            uart::puts("[test] clock 49 switched on\n");
            0
        }
        (20, 0, 3) if second == 29 => {
            uart::puts("[test] reset 29 put on and taken off\n");
            0
        }
        // Offered: 306, 408 and 612 MHz. Anything else goes up to the next.
        (22, 3, 41) => {
            let offered = [
                (FIRST_HZ, ""),
                (408_000_000, "rate-round-up"),
                (612_000_000, "rate-round-up-612"),
            ];
            let rounded = offered
                .into_iter()
                .filter(|(_, flag)| flag.is_empty() || !has(flag))
                .map(|(hz, _)| hz)
                .find(|hz| *hz >= asked)
                .unwrap_or(918_000_000);
            set_hz(&mut data, rounded);
            0
        }
        (22, 1, 41) if GPC.load(Relaxed) => {
            let hz = GPC_HZ.load(Relaxed);
            let other = hz > FIRST_HZ && has("rate-read-other");
            set_hz(&mut data, if other { hz - 6_000_000 } else { hz });
            0
        }
        (22, 2, 41) if GPC.load(Relaxed) => {
            let above = GPC_HZ.load(Relaxed) > FIRST_HZ;
            if asked > FIRST_HZ && has("rate-refuse")
                || asked == 612_000_000 && has("rate-refuse-612")
            {
                -22
            } else if asked == FIRST_HZ && above && has("rate-back-silent") {
                return Some(None);
            } else {
                let given = if asked > FIRST_HZ && has("rate-other") {
                    400_000_000
                } else {
                    asked
                };
                GPC_HZ.store(given, Relaxed);
                uart::puts("[test] GPC clock now at ");
                uart::put_dec(given);
                uart::puts(" Hz\n");
                set_hz(&mut data, given);
                0
            }
        }
        // The question is taken without an error. Whether the message is
        // known is the answer's first word.
        (23, ..) if matches!(first, 68 | 83) => {
            data[0] = if old { -19i32 as u32 } else { 0 };
            0
        }
        (31, ..) if old => -19,
        (31, ..) => {
            data[0] = if has("memory-no-target") { 2 } else { 3 };
            data[1..7].copy_from_slice(&[204_000, 100_000, 665_600, 90_000, 2_133_000, 80_000]);
            if has("memory-no-target") {
                data[5] = 0;
                data[6] = 0;
            }
            0
        }
        (22, 1, 31) if memory_hz().is_some() => {
            set_hz(&mut data, memory_hz()?);
            0
        }
        (83, ..) if first == 1 => {
            if old || (second == 2 && has("rate-no-floor")) {
                -19
            } else {
                0
            }
        }
        // The floor, for the CPU's cluster 0 (client 2) in kHz, or its taking back.
        (83, ..) if first == 2 => {
            let (figure, unit) = (word(6), word(7) & 0xFF);
            if figure != 0 && has("floor-silent") {
                floor_without_an_answer();
                return Some(None);
            }
            let known =
                (second, word(4), word(5), unit) == (2, 0, 0, 1) && matches!(figure, 0 | 2_133_000);
            if !known {
                uart::puts("[test] ERROR: a memory request that is not the floor\n");
                -22
            } else if figure != 0 && has("floor-refuse") {
                -22
            } else if figure == 0 && has("floor-back-silent") {
                return Some(None);
            } else {
                let kept = figure == 0 && has("floor-kept") && FLOOR.load(Relaxed);
                let held = figure != 0 && !has("floor-other");
                if kept {
                    uart::puts("[test] memory floor kept, and nobody is told\n");
                } else {
                    floor_changes(held);
                    uart::puts("[test] memory floor now ");
                    uart::put_dec(u64::from(if held { figure } else { 0 }));
                    uart::puts(" kHz\n");
                }
                let moves = has("floor-other") || has("memory-moves");
                set_hz(
                    &mut data,
                    match (held, moves) {
                        (true, _) => MEMORY_HZ,
                        (false, true) => MEMORY_OTHER_HZ,
                        (false, false) => 204_000_000,
                    },
                );
                0
            }
        }
        // The strap: one command, one id, one value, before the GPU's power.
        (68, ..) => {
            if (first, second, word(4)) != (1, 3, 0xC) {
                uart::puts("[test] ERROR: a strap that is not the one for two TPCs\n");
                -22
            } else if crate::gpu_test::power_asked() {
                uart::puts("[test] ERROR: the strap came after the GPU's power was asked for\n");
                -22
            } else if has("strap-refuse") {
                -13
            } else if has("strap-unknown") {
                -19
            } else {
                STRAP.store(true, Relaxed);
                uart::puts("[test] strap taken: TPCs 2 and 3 off\n");
                0
            }
        }
        (67, ..) if first == 0 => {
            let reference = if has("cpu-odd") {
                38_000_000
            } else {
                38_400_000
            };
            let highest = if has("cpu-narrow") { 105 } else { 155 };
            data[..3].copy_from_slice(&[reference, 3 << 16 | 1, 9 << 16 | highest]);
            0
        }
        (84, ..) => {
            set_bytes(&mut data, 1, &[1]);
            data[6 + 1] = 5;
            0
        }
        (27, ..) if first == 4 && second == 8 => {
            data[0] = 105_000;
            0
        }
        (27, ..) if temperature && second == 8 => {
            let flag = if raised() { "heat-raised=" } else { "heat=" };
            data[0] = value_of(flag)?.parse::<i32>().ok()? as u32;
            0
        }
        _ => return None,
    };
    Some(Some((error, data)))
}
