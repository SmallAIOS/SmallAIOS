// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! TEST BUILDS ON QEMU ONLY. Stands in for what the stages of `rates.rs`
//! read: more answers of the power controller, the CPU's rate registers, the
//! pins and the bus controller with the module's power sensor behind it. It
//! is told what goes wrong by the flags of `cooling_test.rs`:
//!
//! | Flag | Effect |
//! |---|---|
//! | `rate-trace` | every request that reaches the power controller is printed word for word, the temperature's apart |
//! | `rate-old-firmware` | the firmware knows neither message 68 nor 83, and has no memory table |
//! | `rate-no-floor` | message 83 has no command 2 |
//! | `rate-recorded-t0` | as if the repository recorded stage T0 as passed on the board |
//! | `pins-unset` | the data line's pin has its output off |
//! | `i2c-clock-off`, `i2c-clock-fast` | the bus controller's clock is off at first; it runs at 800 MHz |
//! | `ina-absent`, `ina-busy`, `ina-lost`, `ina-deaf`, `ina-empty` | nobody answers at the sensor's address; a message never ends; the bus is somebody else's; the controller never takes its set-up; a read ends without data |
//! | `power=MV/MA` | what the module's input shows, in mV and mA; without it 5064 and 1016 |
//!
//! And for the stage `drill`, while the GPC clock is above 306 MHz:
//!
//! | Flag | Effect |
//! |---|---|
//! | `power-raised=MV/MA`, `heat-raised=T` | the module's input; the chip's temperature in thousandths of a degree |
//! | `ina-absent-raised` | the sensor stops answering |
//! | `load-wrong` | a result of the load is wrong |
//! | `rate-round-up` | 408 MHz is not offered: "round rate" answers 612 MHz |
//! | `rate-refuse`, `rate-other`, `rate-read-other` | a rate above 306 MHz is refused; 400 MHz is set and reported instead; the rate read afterwards is 6 MHz lower |
//! | `rate-back-silent` | the request to go back to 306 MHz is never answered |
//!
//! Message 68, the strap, has no stand-in: no image can send it yet.

#![cfg(all(feature = "rates-test", target_os = "uefi"))]

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use smallaios_kernel::sched::timer::read_cntfrq;
use smallaios_kernel::tegra234::i2c::stand_in::{Mood, StandIn};
use smallaios_kernel::tegra234::i2c::{Registers, PIN_I2C2_SCL, PIN_I2C2_SDA};
use smallaios_kernel::tegra234::rates::{CCPLEX_BASE, REPLY_WORDS};
use smallaios_kernel::tegra234::stage::{Image, Stage};

use crate::cooling_test::{has, value_of};
use crate::{interrupts, uart};

/// The two stages that read, and the drill with its one rate.
pub const IMAGE: Image<'static> = Image {
    stages: &[(Stage::T0, &[]), (Stage::T1, &[]), (Stage::Drill, &[408])],
};
pub const LISTED_HZ: [u64; 1] = [408_000_000];
/// The load after each step: long enough for a few looks.
pub const LOAD_SECONDS: u64 = 3;

const FIRST_HZ: u64 = 306_000_000;
/// The GPC clock's rate while the drill runs.
static GPC_HZ: AtomicU64 = AtomicU64::new(FIRST_HZ);
static DRILL: AtomicBool = AtomicBool::new(false);
/// Whether the stage file names a stage that is offered. Without one the
/// power controller's stand-in answers as it does in an image without the
/// stages.
static STAGE: AtomicBool = AtomicBool::new(false);
static I2C_ASKED_ON: AtomicBool = AtomicBool::new(false);

pub fn recorded(stage: Stage) -> bool {
    stage == Stage::T0 && has("rate-recorded-t0")
}

pub fn stage_named() {
    STAGE.store(true, Relaxed);
}

pub fn drill_begins() {
    DRILL.store(true, Relaxed);
}

fn raised() -> bool {
    DRILL.load(Relaxed) && GPC_HZ.load(Relaxed) > FIRST_HZ
}

/// A piece of load. Its result is wrong if a flag says so.
pub fn load() -> Result<(), &'static str> {
    if raised() && has("load-wrong") {
        return Err("a compared result differs, as the test asked");
    }
    Ok(())
}

/// The rate number of the working core: 75, which is 960 MHz with the limits
/// below.
const CPU_N: u32 = 75;
const CPU_KHZ: u128 = 960_000;

pub fn read32(address: u64) -> Result<u32, &'static str> {
    match address {
        PIN_I2C2_SCL => Ok(0x440),
        PIN_I2C2_SDA if has("pins-unset") => Ok(0x450),
        PIN_I2C2_SDA => Ok(0x440),
        _ if address == CCPLEX_BASE + 0x2000 => Ok(CPU_N),
        _ => Err("the stand-in has no such register"),
    }
}

/// A core's two counters: 408 MHz above, the core's clock below.
pub fn read64(address: u64) -> Result<u64, &'static str> {
    if address != CCPLEX_BASE + 0x39000 {
        return Err("the stand-in has no such register");
    }
    let (now, second) = (
        u128::from(interrupts::vcounter()),
        u128::from(read_cntfrq()),
    );
    let reference = (now * 408_000_000 / second) as u32;
    let core = (now * CPU_KHZ * 1000 / second) as u32;
    Ok(u64::from(reference) << 32 | u64::from(core))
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

fn controller() -> &'static mut StandIn {
    // SAFETY: as for `Sync` above; no reference outlives a call of `I2c`.
    let stand_in = unsafe { &mut *CONTROLLER.0.get() };
    stand_in.mood = if has("ina-absent") || (raised() && has("ina-absent-raised")) {
        Mood::Absent
    } else if has("ina-busy") {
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
    let raised = if raised() {
        value_of("power-raised=")
    } else {
        None
    };
    let (millivolts, milliamps) = raised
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
    fn now(&mut self) -> u64 {
        controller().now()
    }
}

/// What the stand-in saw of the sensor so far.
pub fn report() {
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
        66 => 3,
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

/// What the power controller answers. `None`: not ours, somebody else
/// answers. `Some(None)`: taken, and never answered.
pub fn answer(word: &dyn Fn(usize) -> u32) -> Option<Option<Answer>> {
    let (number, first, second) = (word(0), word(2), word(3));
    let (command, clock) = (first >> 24, first & 0xFF_FFFF);
    let temperature = number == 27 && first == 1;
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
            let offered = [FIRST_HZ, 408_000_000, 612_000_000];
            let skip = usize::from(has("rate-round-up"));
            let rounded = offered
                .into_iter()
                .enumerate()
                .filter(|(i, _)| *i != skip || skip == 0)
                .map(|(_, hz)| hz)
                .find(|hz| *hz >= asked)
                .unwrap_or(612_000_000);
            set_hz(&mut data, rounded);
            0
        }
        (22, 1, 41) if DRILL.load(Relaxed) => {
            let hz = GPC_HZ.load(Relaxed);
            let other = raised() && has("rate-read-other");
            set_hz(&mut data, if other { hz - 6_000_000 } else { hz });
            0
        }
        (22, 2, 41) if DRILL.load(Relaxed) => {
            if asked > FIRST_HZ && has("rate-refuse") {
                -22
            } else if asked == FIRST_HZ && raised() && has("rate-back-silent") {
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
        (23, ..) if matches!(first, 68 | 83) => {
            if old {
                -19
            } else {
                0
            }
        }
        (31, ..) if old => -19,
        (31, ..) => {
            data[0] = 3;
            data[1..7].copy_from_slice(&[204_000, 100_000, 665_600, 90_000, 2_133_000, 80_000]);
            0
        }
        (83, ..) if first == 1 => {
            if old || (second == 2 && has("rate-no-floor")) {
                -19
            } else {
                0
            }
        }
        (67, ..) if first == 0 => {
            data[..3].copy_from_slice(&[38_400_000, 3 << 16 | 1, 9 << 16 | 155]);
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
        (27, ..) if temperature && second == 8 && raised() => {
            data[0] = value_of("heat-raised=")?.parse::<i32>().ok()? as u32;
            0
        }
        _ => return None,
    };
    Some(Some((error, data)))
}
