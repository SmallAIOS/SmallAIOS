// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The GPU's own table of its devices, and which copy engine step 6 takes from
//! it, with the runlist, the PBDMA and the channel table that belong to it.
//!
//! None of these numbers is known before a board has said them. So each is
//! read and compared with what the register lists in `regs.rs` cover. One
//! outside of that is no sign of a broken board: the lists must then be
//! widened, after somebody has looked at the printed table.

use core::fmt;

use super::access::{Part, Window};
use super::regs::{self, Register, Unit};
use super::steps::{Board, Failure, Going};

/// The rows of one device, zero where there is none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Device {
    pub rows: [u32; regs::DEVICE_ROWS_MOST as usize],
    count: u32,
}

impl Device {
    pub const fn kind(&self) -> u32 {
        self.rows[0] >> regs::DEVICE_TYPE_SHIFT & regs::DEVICE_TYPE_MASK
    }
    pub const fn number(&self) -> u32 {
        self.rows[0] >> regs::DEVICE_NUMBER_SHIFT & regs::DEVICE_NUMBER_MASK
    }
    pub const fn is_engine(&self) -> bool {
        self.rows[1] >> regs::DEVICE_IS_ENGINE_BIT & 1 == 1
    }
    pub const fn reset(&self) -> u32 {
        self.rows[1] & regs::DEVICE_RESET_MASK
    }
    /// Where the registers of its runlist begin.
    const fn runlist(&self) -> u32 {
        self.rows[2] & regs::DEVICE_RUNLIST_MASK
    }
    /// Its number on that runlist.
    const fn place(&self) -> u32 {
        self.rows[2] & regs::DEVICE_PLACE_MASK
    }
}

impl fmt::Display for Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c] = self.rows;
        write!(
            f,
            "type {}, number {}: {a:#010x} {b:#010x} {c:#010x}",
            self.kind(),
            self.number()
        )?;
        if self.is_engine() {
            write!(
                f,
                ", engine, reset {}, runlist {:#x}, its engine {}",
                self.reset(),
                self.runlist(),
                self.place()
            )?;
        }
        Ok(())
    }
}

/// Read the whole table. `each` gets every device. Returns the number of rows.
pub(super) fn read_table<B: Board>(
    window: &mut Window<B::Registers>,
    going: &mut Going<'_, B>,
    mut each: impl FnMut(Device) -> Result<(), Failure>,
) -> Result<u32, Failure> {
    going.next(format_args!(
        "read the device table, {:#08x} and from {:#08x}",
        regs::DEVICE_TABLE.offset(),
        regs::DEVICE_ROWS.offset()
    ))?;
    let table = window.read_quietly(regs::DEVICE_TABLE)?;
    let rows = table >> regs::TABLE_ROWS_SHIFT;
    if table & regs::TABLE_VERSION_MASK != regs::TABLE_VERSION
        || !(1..=regs::TABLE_ROWS_MOST).contains(&rows)
    {
        return Err(Failure::DeviceTable(table));
    }
    let mut read = |index| {
        let row = regs::DEVICE_ROWS.row(index);
        window.read_quietly(row.ok_or(Failure::DeviceTable(table))?)
    };
    let mut index = 0;
    while index < rows {
        let first = read(index)?;
        index += 1;
        if first == 0 {
            continue;
        }
        let mut device = Device {
            rows: [first, 0, 0],
            count: 1,
        };
        let mut last = first;
        while last >> regs::ROW_MORE_BIT & 1 == 1 {
            if index == rows {
                return Err(Failure::DeviceRows("its last device is cut off"));
            }
            if device.count == regs::DEVICE_ROWS_MOST {
                return Err(Failure::DeviceRows("a device has too many rows"));
            }
            last = read(index)?;
            device.rows[device.count as usize] = last;
            device.count += 1;
            index += 1;
        }
        each(device)?;
    }
    Ok(rows)
}

/// How many devices we remember.
const MOST: usize = 64;

/// All devices of the table.
pub(super) struct Devices {
    all: [Option<Device>; MOST],
    pub rows: u32,
}

impl Devices {
    pub fn read<B: Board>(
        window: &mut Window<B::Registers>,
        going: &mut Going<'_, B>,
    ) -> Result<Self, Failure> {
        let mut all = [None; MOST];
        let mut free = all.iter_mut();
        let rows = read_table(window, going, |device| {
            let place = free.next();
            *place.ok_or(Failure::DeviceRows("it has too many devices"))? = Some(device);
            Ok(())
        })?;
        Ok(Self { all, rows })
    }

    pub fn each(&self) -> impl Iterator<Item = &Device> {
        self.all.iter().flatten()
    }

    pub fn copy_engines(&self) -> impl Iterator<Item = &Device> {
        self.each()
            .filter(|device| device.kind() == regs::DEVICE_COPY)
    }

    /// The bits of all copy engines in [`regs::ENGINES_SWITCH`]. None may be
    /// the bit of another engine, such as graphics engine 1.
    pub fn copy_resets(&self) -> Result<u32, Failure> {
        let mut bits = 0;
        for device in self.copy_engines().filter(|device| device.is_engine()) {
            let reset = device.reset();
            let is_anothers = self.each().any(|other| {
                other.kind() != regs::DEVICE_COPY && other.is_engine() && other.reset() == reset
            });
            if reset >= regs::ENGINES_BITS || reset == regs::GRAPHICS_RESET || is_anothers {
                return Err(Failure::NoCopyEngine(
                    "one of them has a reset number that cannot be right",
                ));
            }
            bits |= 1 << reset;
        }
        Ok(bits)
    }

    /// Which of the runlists that we have registers for is the graphics
    /// engine's. Steps 6 and the probe after it look at it, and do not use it.
    pub fn graphics_runlist(&self) -> Option<u32> {
        self.find_graphics().ok()
    }

    /// The graphics engine for step 7.
    pub fn graphics_engine(&self) -> Result<Engine, Failure> {
        let runlist = self.find_graphics()?;
        Ok(Engine::Graphics(GraphicsEngine { runlist }))
    }

    /// The runlist of graphics engine 0: the first on it, with the reset number
    /// that no step after the third ever writes. Our board has a graphics
    /// engine 1, too, which is in reset and has a runlist of its own. Nobody
    /// uses that one, so it must not share anything with ours.
    fn find_graphics(&self) -> Result<u32, Failure> {
        let wrong = |why| Err(Failure::DeviceRows(why));
        let graphics = |device: &&Device| device.kind() == regs::DEVICE_GRAPHICS;
        let is_ours = |device: &&Device| device.number() == 0;
        let mut ours = self.each().filter(graphics).filter(is_ours);
        let (Some(device), None) = (ours.next(), ours.next()) else {
            return wrong("it does not have one graphics engine 0");
        };
        if !device.is_engine()
            || device.count != regs::DEVICE_ROWS_MOST
            || (device.place(), device.reset()) != (0, regs::GRAPHICS_RESET)
        {
            return wrong("its graphics engine 0 has other numbers than we know");
        }
        let mut others = self.each().filter(graphics).filter(|d| !is_ours(d));
        if others.any(|other| {
            other.runlist() == device.runlist()
                || other.is_engine() && other.reset() == device.reset()
        }) {
            return wrong("another graphics engine has the runlist or the reset of number 0");
        }
        match runlist_number(device.runlist()) {
            Some(runlist) => Ok(runlist),
            None => wrong("its graphics engine 0 has a runlist that we have no registers for"),
        }
    }

    /// The reset bits of all engines on the runlist of `engine`. One that is in
    /// reset stops the PBDMA before the first command, also when the channel is
    /// not for it.
    pub fn resets_on_runlist_of(&self, engine: &Engine) -> Result<u32, Failure> {
        let runlist = engine.runlist(regs::RUNLIST_CONFIG).offset();
        let mut bits = 0;
        for device in self.each().filter(|device| device.is_engine()) {
            if device.runlist() != runlist {
                continue;
            }
            if device.reset() >= regs::ENGINES_BITS {
                return Err(Failure::DeviceRows(
                    "an engine beside the graphics engine has a reset number that cannot be right",
                ));
            }
            bits |= 1 << device.reset();
        }
        Ok(bits)
    }

    /// The copy engine to use: the first one with a runlist of its own.
    pub fn choose(&self) -> Result<CopyEngine, Failure> {
        let fits = |device: &&Device| {
            let shared = self
                .each()
                .filter(|other| other.is_engine() && other.runlist() == device.runlist());
            device.is_engine()
                && device.count == regs::DEVICE_ROWS_MOST
                && (regs::COPY_FIRST..regs::COPY_ENGINES).contains(&device.number())
                && device.place() == 0
                && shared.count() == 1
                && runlist_number(device.runlist()).is_some()
        };
        let found = self.copy_engines().filter(fits).min_by_key(|d| d.number());
        let device = found.ok_or(Failure::NoCopyEngine(
            "none has a runlist of its own that we have registers for",
        ))?;
        Ok(CopyEngine {
            number: device.number(),
            reset: device.reset(),
            // It fits, so there is one.
            runlist: runlist_number(device.runlist()).unwrap_or(0),
        })
    }
}

/// Which of the runlists this is that we have registers for.
fn runlist_number(address: u32) -> Option<u32> {
    (0..regs::RUNLISTS).find(|number| {
        let first = regs::RUNLIST_CONFIG.row(*number);
        first.is_some_and(|first| first.offset() == address)
    })
}

/// The copy engine of step 6. Only the device table makes one.
#[derive(Debug)]
pub(super) struct CopyEngine {
    number: u32,
    reset: u32,
    runlist: u32,
}

/// One register of several of a kind. The number is one of those there are.
pub(super) fn one(register: Register, number: u32) -> Register {
    register.row(number).unwrap_or(register)
}

/// So many bytes of registers of a unit, only to look at.
pub(super) fn only_to_read(unit: Unit, first: Register, bytes: u32) -> Part {
    Part {
        write: false,
        ..part(unit, first, bytes)
    }
}

fn part(unit: Unit, first: Register, bytes: u32) -> Part {
    Part {
        unit,
        start: first.offset(),
        bytes,
        write: true,
    }
}

impl CopyEngine {
    /// A register of its runlist, of its own.
    pub fn copy(&self, register: Register) -> Register {
        one(register, self.number)
    }
    /// Its bit in [`regs::ENGINES_SWITCH`].
    pub const fn bit(&self) -> u32 {
        1 << self.reset
    }

    pub(super) fn part(&self) -> Part {
        let first = self.copy(regs::COPY_STATUS);
        part(Unit::CopyEngine, first, regs::COPY_STRIDE)
    }
}

impl fmt::Display for CopyEngine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "copy engine {}, reset number {}, runlist at {:#x}",
            self.number,
            self.reset,
            one(regs::RUNLIST_CONFIG, self.runlist).offset()
        )
    }
}

/// The graphics engine, which computes, too. Only the device table makes one.
#[derive(Debug)]
pub(super) struct GraphicsEngine {
    runlist: u32,
}

/// The engine behind the runlist that a step uses.
#[derive(Debug)]
pub(super) enum Engine {
    Copy(CopyEngine),
    Graphics(GraphicsEngine),
}

impl Engine {
    /// A register of its runlist, of its own.
    pub fn runlist(&self, register: Register) -> Register {
        let (Self::Copy(CopyEngine { runlist, .. }) | Self::Graphics(GraphicsEngine { runlist })) =
            self;
        one(register, *runlist)
    }
    pub(super) fn runlist_part(&self) -> Part {
        let first = self.runlist(regs::RUNLIST_CONFIG);
        part(Unit::Runlist, first, regs::RUNLIST_STRIDE)
    }
    /// Where it shows its events, and those that are trouble.
    pub fn events(&self) -> (Register, u32) {
        match self {
            Self::Copy(engine) => (engine.copy(regs::COPY_EVENTS), u32::MAX),
            Self::Graphics(_) => (regs::GR_INTERRUPTS, regs::GRAPHICS_ERRORS),
        }
    }
}

impl fmt::Display for Engine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Copy(engine) => engine.fmt(f),
            Self::Graphics(_) => write!(
                f,
                "graphics engine 0, runlist at {:#x}",
                self.runlist(regs::RUNLIST_CONFIG).offset()
            ),
        }
    }
}

/// What stands between a runlist and its engine, by number.
#[derive(Debug)]
pub(super) struct Host {
    engine: Engine,
    doorbell: u32,
    pbdma: u32,
    /// A second PBDMA, which never gets anything of ours.
    other: Option<u32>,
    table: u32,
    /// Whether its channel table is one of those that we know of.
    expected: bool,
}

/// The number of a PBDMA, if its address is the one that belongs to it.
pub(super) fn pbdma_number(value: u32) -> Option<u32> {
    let number = value & regs::PBDMA_NUMBER_MASK;
    let first = regs::PBDMA_PUT.row(number)?;
    let valid = value >> regs::PBDMA_VALID_BIT & 1 == 1;
    (valid && value & regs::PBDMA_ADDRESS_MASK == first.offset()).then_some(number)
}

/// The number of a channel table, from what a runlist says about it, if it is
/// one that we have registers for: where a table of this size can lie, in the
/// space from the graphics engine's on.
pub(super) fn channel_table(channels: u32) -> Option<u32> {
    let table = channels & !regs::CHANNELS_MASK;
    let mut tables = 0..regs::CHANNEL_TABLES;
    let found = tables.find(|number| {
        let first = regs::CHANNEL_1.row(*number);
        first.is_some_and(|first| {
            first.offset() == table + regs::CHANNEL_BYTES * regs::CHANNEL_NUMBER
        })
    });
    found.filter(|_| channels & regs::CHANNELS_MASK == regs::CHANNELS_2048)
}

impl Host {
    /// From what the runlist says about its channels, its doorbell, and its
    /// PBDMA. What it says about a second one ends nothing. Nor does what the
    /// graphics engine's runlist says about its channels, `of_graphics`. A copy
    /// engine must have another channel table than that one: if it did not
    /// answer, that is the first.
    pub fn new(
        engine: Engine,
        [channels, doorbell, pbdma]: [u32; 3],
        other: Option<u32>,
        of_graphics: Option<u32>,
    ) -> Result<Self, Failure> {
        let wrong = |register, value| {
            Err(Failure::Runlist(
                engine.runlist(register),
                value,
                "that is not what we have registers for",
            ))
        };
        let not_ours = match engine {
            Engine::Copy(_) => of_graphics.and_then(channel_table).or(Some(0)),
            Engine::Graphics(_) => None,
        };
        let table = channel_table(channels).filter(|number| Some(*number) != not_ours);
        let Some(table) = table else {
            return wrong(regs::RUNLIST_CHANNELS, channels);
        };
        let number = doorbell >> regs::DOORBELL_SHIFT;
        if number >= regs::DOORBELL_END {
            return wrong(regs::RUNLIST_DOORBELL, doorbell);
        }
        let Some(first) = pbdma_number(pbdma) else {
            return wrong(regs::RUNLIST_PBDMA, pbdma);
        };
        let expected = match engine {
            // As many as there are runlists, one after the other.
            Engine::Copy(_) => (1..regs::RUNLISTS).contains(&table),
            Engine::Graphics(_) => table == 0,
        };
        Ok(Self {
            engine,
            doorbell: number,
            pbdma: first,
            other: other.and_then(pbdma_number).filter(|other| *other != first),
            table,
            expected,
        })
    }

    pub const fn engine(&self) -> &Engine {
        &self.engine
    }
    pub const fn is_expected(&self) -> bool {
        self.expected
    }
    pub const fn doorbell(&self) -> u32 {
        self.doorbell
    }
    pub fn runlist(&self, register: Register) -> Register {
        self.engine.runlist(register)
    }
    /// The copy engine of step 6. Step 7 has none.
    pub const fn copy_engine(&self) -> Option<&CopyEngine> {
        match &self.engine {
            Engine::Copy(engine) => Some(engine),
            Engine::Graphics(_) => None,
        }
    }
    pub fn pbdma(&self, register: Register) -> Register {
        one(register, self.pbdma)
    }
    /// The same of the second one, if there is one.
    pub fn other_pbdma(&self, register: Register) -> Option<Register> {
        self.other.and_then(|number| register.row(number))
    }
    pub fn channel(&self) -> Register {
        one(regs::CHANNEL_1, self.table)
    }

    pub(super) fn parts(&self) -> [Option<Part>; 3] {
        let of = |first| part(Unit::Pbdma, first, regs::PBDMA_STRIDE);
        [
            Some(of(self.pbdma(regs::PBDMA_PUT))),
            self.other_pbdma(regs::PBDMA_PUT).map(|first| Part {
                write: false,
                ..of(first)
            }),
            Some(part(Unit::Channels, self.channel(), regs::CHANNEL_BYTES)),
        ]
    }
}

impl fmt::Display for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}, doorbell number {}, PBDMA {} at {:#x}, channel 1 at {:#x}",
            self.engine,
            self.doorbell,
            self.pbdma,
            self.pbdma(regs::PBDMA_PUT).offset(),
            self.channel().offset()
        )?;
        if let Some(other) = self.other {
            write!(f, ", second PBDMA {other}")?;
        }
        Ok(())
    }
}
