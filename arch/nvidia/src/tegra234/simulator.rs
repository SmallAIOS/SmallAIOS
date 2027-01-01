// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! A pretend Orin for the tests: power controller, GPU registers and page
//! table entries, with faults on request. Written from the documents and not
//! with the driver's constants, so that a wrong one shows.
//!
//! The power controller sits behind the kernel's real client, which the
//! simulated temperature monitor shares. Touching a register without its
//! power or clock panics, as the real chip would stop. So does touching the
//! graphics engine or its GPC while it is in reset or its clock is stopped,
//! and giving the GPU an address that is not a cleaned page of its memory.
//!
//! What it models because a driver may get it wrong: writes are posted, so a
//! refusal shows only after a fence was read; an error flag stays set, one
//! for each part; and the CPU sees what the GPU wrote to memory only after it
//! has invalidated its caches.

#[cfg(feature = "orin-rates")]
extern crate std;

use alloc::{
    boxed::Box,
    format,
    rc::Rc,
    string::{String, ToString},
    vec::Vec,
};
use core::cell::RefCell;
use core::fmt;

use smallaios_kernel::fdt::Fdt;
use smallaios_kernel::tegra234::bpmp::{
    Channel, Client, Error, Page, Request, ACK, ESTABLISHED, MESSAGE, READ_COUNT, STATE, SYNC,
    WRITE_COUNT,
};
use smallaios_kernel::work_gate::Reason;

use super::access::{Powered, Registers};
use super::acr_simulator::Gsp;
use super::answer::Model;
use super::context_simulator::Engine;
use super::copy::Choice;
use super::copy_simulator::{Copy, DEVICES, ENGINES};
use super::image::Image;
use super::matrix::Case;
use super::pmu_simulator::Pmu;
use super::region::{High, Ours, Region, Window as WeightWindow};
use super::steps::{Board, Memory, WATCH_SECONDS};
use super::vector_simulator::Program;
use super::window;

/// Counts per second: one count is a microsecond.
pub const SECOND: u64 = 1_000_000;
const BPMP_LIMIT: u64 = SECOND / 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A message the power controller took: number and the first four words.
    /// Not those about the temperature.
    Asked([u32; 5]),
    Read(u32),
    Wrote(u32, u32),
    Mapped,
    /// Cleaned and invalidated: start and length.
    Cleaned(u64, u64),
    Announced(String),
    Said(String),
    /// Waited for the serial port.
    Flushed,
}

/// How the power controller treats one kind of message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Treatment {
    Refuse(i32),
    /// Only for a clock that is off, or only for one that is on.
    RefuseOff(i32),
    RefuseOn(i32),
    Silent,
    /// Its message counter jumps.
    Miscount,
    /// Answers with these words.
    Answer([u32; 2]),
    /// The same, only for a clock that is on.
    AnswerOn([u32; 2]),
}

/// How many reads each thing takes until it shows. `u32::MAX`: for ever.
#[derive(Debug, Clone, Copy)]
pub struct Delays {
    pub engine_off: u32,
    pub engine_on: u32,
    pub gpc: u32,
    /// FECS, GPCCS: until it answers, until its data is cleared, and its code.
    pub answers: [u32; 2],
    pub data: [u32; 2],
    pub code: [u32; 2],
    pub idle: u32,
    pub acknowledge: u32,
}

/// Error flags: ring, ring for the GPCs, bus.
pub type Flags = [u32; 3];

/// Whether this read is one of those that have not got there yet.
pub(super) fn waits(left: &mut u32) -> bool {
    let waits = *left > 0;
    *left -= u32::from(waits && *left != u32::MAX);
    waits
}

pub struct Chip {
    pub time: u64,
    pub events: Vec<Event>,
    /// Message number and first word, and what happens to it.
    pub treatments: Vec<(u32, u32, Treatment)>,
    /// Register reads that differ from a good chip's.
    pub values: Vec<(u32, u32)>,
    /// How often the ring's command reads as busy. `u32::MAX`: for ever.
    pub ring_busy: u32,
    pub temperatures: Vec<u64>,
    pub reads_and_writes: usize,
    /// When each of them was.
    pub times: Vec<u64>,
    power: bool,
    clocks: Vec<u32>,
    rates: Vec<(u32, u64)>,
    /// GPC clocks, and the rate each had when it was switched on.
    pub gpcs_started_at: Vec<(u32, u64)>,
    ring_started: bool,
    /// Rows of the device table.
    pub devices: Vec<u32>,
    pub delays: Delays,
    /// Bits of 0x600, and others in it that change with each write.
    pub engines: u32,
    pub others_change: u32,
    gpc_held_since: Option<u64>,
    /// The kernel was told that the GPU changes from now on.
    told: bool,
    /// The reset is over, and FECS and GPCCS have answered since.
    was_reset: bool,
    answered: [bool; 2],
    channel_access: u32,
    /// Writes to these addresses are refused, with these flags.
    pub refuse: Vec<(u32, Flags)>,
    /// Refused, but not reported yet: one fence for the system part and the
    /// bus, one for the GPCs.
    posted: Flags,
    acknowledging: u32,
    refused_address: [u32; 2],
    pub flags: Flags,
    /// At the first read of this register, these errors happen.
    pub flags_at: Option<(u32, Flags)>,
    /// Flags that the reset sets, and those that nothing clears.
    pub flags_by_reset: Flags,
    pub flags_stay: Flags,
    /// Registers that read back with these bits changed once written.
    pub keeps_wrong: Vec<(u32, u32)>,
    kept: Vec<(u32, u32)>,
    /// This read, counted from the first of all, gives this value.
    pub bad_read: Option<(usize, u32)>,
    /// And that it leaves an error flag.
    pub bad_read_is_noted: bool,
    /// Registers that give one error answer, noted, after so many good ones
    /// in step 8.
    pub bad_turns: Vec<(u32, usize)>,
    pub is_step_8: bool,
    pub is_step_9: bool,
    pub reads: usize,
    /// With the files of step 4.
    pub gsp: Option<Gsp>,
    /// For step 5.
    pub pmu: Option<Pmu>,
    is_step_5: bool,
    /// For step 6.
    pub copy: Option<Copy>,
    is_step_6: bool,
    /// For step 7.
    pub engine: Option<Engine>,
    is_step_7: bool,
    /// What changes when step 7 begins.
    pub at_step_7: Option<Box<dyn FnOnce(&mut Chip)>>,
    /// The code of the kernels that it knows, for step 8.
    pub at_step_8: Option<Vec<(Vec<u8>, Program)>>,
    /// Another treatment of a message, from step 6 on.
    pub treat_in_step_6: Option<(u32, u32, Treatment)>,
    /// Microseconds for an access to a register.
    pub access_takes: u64,
    /// Microseconds for a line on serial. Only counted with step 5, whose
    /// lines come while a program waits. The steps before print up to four
    /// between two looks at the temperature.
    pub line_takes: u64,
    /// The GPC's clock from so long after the PMU's start on.
    pub gpc_rate_later: Option<(u64, u64)>,
    /// The GPU's memory with its guards, and what of it was cleaned.
    span: (u64, u64),
    cleaned: Vec<(u64, u64)>,
    pages: Vec<u64>,
    /// The GPU writes to this address at that access, counted from the first
    /// of all. The CPU does not see it at once.
    pub stray: Option<(usize, u64)>,
    pub strayed: Vec<u64>,
    // The shared pages of the channel.
    send: [u32; 64],
    receive: [u32; 64],
}

pub type Shared = Rc<RefCell<Chip>>;

impl Chip {
    /// The registers of a good Orin NX, as far as anybody saw one.
    fn register(&self, offset: u32) -> u32 {
        if let Some((_, value)) = self.values.iter().find(|(o, _)| *o == offset) {
            return *value;
        }
        match offset {
            0 => 0xb7b0_00a1,
            0x82_0434 | 0x82_0410 | 0x82_05ec => 1,
            0x82_0684 | 0x82_1040 => 0,
            0x82_0c1c => 2,
            0x12_0050 => 1,
            0x12_0058 => self.flags[0],
            0x12_005c => self.flags[1],
            0x1100 => self.flags[2],
            0x02_24fc => (self.devices.len() as u32) << 20 | 2,
            0x02_2800..0x02_2c00 => self.devices[(offset as usize - 0x02_2800) / 4],
            0x200 => 0x5000_0020,
            0x02_0200 => 0x000a_2601,
            0x02_0204..0x02_0218 => 0x000a_2610,
            0x12_006c | 0x10_0800 => 2,
            // As on our board: other fields above the last 5 bits.
            0x10_0ec0 => 0x4100_1402,
            // As UEFI may have left them.
            0x10_0c10 | 0x10_0cc8 | 0x10_0ccc | 0x1140 => 0,
            0x40_0500 => self.channel_access,
            0x12_2120 => self.refused_address[0],
            0x12_4120 => self.refused_address[1],
            // One for each part. Gone once acknowledged, like the address.
            0x12_212c if self.refused_address[0] != 0 => 0xbadf_4100,
            0x12_412c if self.refused_address[1] != 0 => 0xbad0_0f01,
            0x12_212c | 0x12_412c => 0,
            // Nobody says what a fence reads.
            0x12_21fc | 0x12_41fc => 0xbadf_5040,
            // Neither for this one while it is held in reset.
            0x41_a610 if self.gpc_held_since.is_some() => 0xbadf_1201,
            0x41_a610 => 1,
            0x50_2608 => 4,
            // 0x4_7f00_0000 and 0x7e0000 more, in units of 4 KiB, from bit 4.
            0x1f_a81c => 0x47_f000 << 4,
            0x1f_a820 => 0x47_f7e0 << 4,
            other => panic!("register {other:#x} is not known to the simulator"),
        }
    }

    /// The PMU, from step 5 on. Before that `acr_simulator.rs` has it.
    fn pmu(&mut self) -> Option<&mut Pmu> {
        self.pmu.as_mut().filter(|_| self.is_step_5)
    }

    /// The host and the copy engine, from step 6 on.
    fn copy(&mut self) -> Option<&mut Copy> {
        self.copy.as_mut().filter(|_| self.is_step_6)
    }

    /// The graphics engine, from step 7 on, and the host.
    fn engine(&mut self) -> Option<(&mut Engine, &mut Copy)> {
        let engine = self.engine.as_mut().filter(|_| self.is_step_7);
        engine.zip(self.copy.as_mut())
    }

    /// Registers whose value depends on how often they were read.
    fn slow_register(&mut self, offset: u32) -> Option<u32> {
        let (time, engines) = (self.time, self.engines);
        if let Some(copy) = self.copy() {
            let value = if offset == 0x600 {
                Some(copy.read_engines(engines))
            } else {
                copy.read(offset, time)
            };
            if value.is_some() {
                return value;
            }
        }
        let of_engine = self
            .engine()
            .and_then(|(engine, copy)| engine.read(offset, time, copy));
        if of_engine.is_some() {
            return of_engine;
        }
        if let Some(value) = self.pmu().and_then(|pmu| pmu.read(offset)) {
            return Some(value);
        }
        let delays = &mut self.delays;
        match offset {
            0x12_004c => {
                assert!(self.ring_started);
                Some(if waits(&mut self.ring_busy) {
                    4
                } else if waits(&mut self.acknowledging) {
                    2
                } else {
                    0
                })
            }
            0x600 => {
                let on = self.engines & 1 << 12 != 0;
                let late = if on {
                    &mut delays.engine_on
                } else {
                    &mut delays.engine_off
                };
                // Reads only count once the driver has written.
                let turned = self.was_reset || !on;
                Some(self.engines ^ u32::from(turned && waits(late)) << 12)
            }
            0x50_2610 => Some(u32::from(
                self.gpc_held_since.is_none() && !waits(&mut delays.gpc),
            )),
            0x40_910c | 0x41_a10c => {
                let i = usize::from(offset == 0x41_a10c);
                if waits(&mut delays.answers[i]) {
                    return Some(0xbadf_1201);
                }
                self.answered[i] = true;
                let data = u32::from(waits(&mut delays.data[i])) << 1;
                let code = u32::from(waits(&mut delays.code[i])) << 2;
                Some(data | code | 1)
            }
            0x40_0700 => Some(0x10 | u32::from(waits(&mut delays.idle))),
            _ => self.gsp.as_mut()?.read(offset),
        }
    }

    /// What a write does. A value or address that the chip must never get
    /// panics.
    fn take(&mut self, offset: u32, value: u32) {
        // Step 2 writes only these.
        let harmless = matches!((offset, value), (0xb8_1610, _) | (0x12_004c, 4));
        assert!(self.told || harmless, "{offset:#x} without a warning");
        let (time, engines) = (self.time, self.engines);
        let of_copy = match self.copy() {
            Some(copy) if offset == 0x600 => {
                self.engines = copy.write_engines(engines, value);
                true
            }
            Some(copy) => copy.write(offset, value, time),
            None => false,
        };
        let of_engine = self
            .engine()
            .is_some_and(|(engine, copy)| engine.write(offset, value, time, copy));
        let of_copy = of_copy || of_engine;
        let cleaned = core::mem::take(&mut self.cleaned);
        let of_pmu = !of_copy
            && self
                .pmu()
                .is_some_and(|pmu| pmu.write((offset, value), &cleaned));
        self.cleaned = cleaned;
        match (offset, value) {
            (0x10_b388, _) if of_pmu => {
                let writes = self.pmu.as_ref().unwrap().writes.clone();
                self.gsp.as_mut().unwrap().written_by_gpu(&writes);
            }
            _ if of_pmu || of_copy => {}
            (0xb8_1610, 0xffff_ffff) | (0x1140, 0x9c00_01fc) => {}
            (0x12_004c, 4) => self.ring_started = true,
            (0x12_004c, 2) => {
                self.acknowledging = self.delays.acknowledge;
                for i in 0..2 {
                    self.flags[i] &= self.flags_stay[i];
                }
                self.refused_address = [0; 2];
            }
            (0x1100, _) => {
                assert_eq!(value, self.flags[2], "not the value that was read");
                self.flags[2] &= self.flags_stay[2];
            }
            (0x10_0c10, _) => self.take_page(u64::from(value) << 8),
            (0x10_0cc8 | 0x10_0ccc, _) => {
                assert_eq!(value & 0xf, 3, "not memory outside the CPU's caches");
                self.take_page(u64::from(value >> 4) << 12);
            }
            (0x600, _) => {
                assert_eq!(
                    (self.engines ^ value) & !(1 << 12),
                    0,
                    "the reset of another engine"
                );
                assert!(self.gpc_held_since.is_none(), "the GPC is still held");
                self.was_reset |= self.engines & 1 << 12 == 0 && value & 1 << 12 != 0;
                self.engines = value ^ self.others_change;
                if self.was_reset {
                    for i in 0..3 {
                        self.flags[i] |= self.flags_by_reset[i];
                    }
                }
            }
            (0x41_a610, 0) => {
                assert_eq!(self.engines & 1 << 12, 0, "the engine still runs");
                self.gpc_held_since = Some(self.time);
            }
            (0x41_a610, 1) => {
                let since = self.gpc_held_since.take().expect("the GPC is not held");
                assert!(self.time - since >= 20, "too short a reset");
            }
            (0x40_0500, _) => {
                assert_eq!(value, self.channel_access | 0x1_0001);
                self.channel_access = value;
            }
            (0x40_0000..0x50_0000, _) => {
                assert_eq!(self.channel_access & 0x1_0001, 0x1_0001, "{offset:#x}");
            }
            _ => {
                let (time, cleaned) = (self.time, &self.cleaned);
                let known = self.gsp.as_mut().is_some_and(|gsp| {
                    gsp.write((offset, value), time, cleaned, &mut self.strayed)
                });
                assert!(known, "nothing may write {value:#x} to {offset:#x}");
            }
        }
        let refused = self.refuse.iter().filter(|(o, _)| *o == offset);
        for (_, flags) in refused {
            for i in 0..3 {
                self.posted[i] |= flags[i];
            }
            for i in 0..2 {
                if flags[i] != 0 {
                    self.refused_address[i] = offset;
                }
            }
        }
        if let Some((_, bits)) = self.keeps_wrong.iter().find(|(o, _)| *o == offset) {
            self.kept.push((offset, value ^ bits));
        } else if matches!(offset, 0x1140 | 0x10_0c10 | 0x10_0cc8 | 0x10_0ccc) {
            self.kept.push((offset, value));
        }
    }

    /// Whether the last access was refused by the PMU or the host.
    fn was_refused(&mut self) -> bool {
        let of_pmu = self.pmu.as_mut().is_some_and(Pmu::was_refused);
        self.copy.as_mut().is_some_and(Copy::was_refused) || of_pmu
    }

    /// The GPU may write to a page from now on.
    fn take_page(&mut self, page: u64) {
        let (start, end) = self.span;
        let base = (start + (1 << 20)).next_multiple_of(2 << 20);
        assert!(
            base <= page && page + 4096 <= base + (64 << 20) && page % 4096 == 0,
            "{page:#x} is not in the GPU's memory"
        );
        assert!(!self.pages.contains(&page), "{page:#x} was given before");
        // Else a cache may still write over it, or hide a stray write.
        for (from, to) in [(page, page + 4096), (start, base), (base + (64 << 20), end)] {
            assert!(
                self.cleaned.iter().any(|(s, l)| *s <= from && to <= s + l),
                "{from:#x} was not cleaned"
            );
        }
        self.pages.push(page);
    }

    /// Before each access.
    fn count(&mut self, offset: u32) {
        self.must_be_awake(offset);
        self.reads_and_writes += 1;
        let time = self.time;
        if let Some(pmu) = self.pmu() {
            pmu.go_on(time);
            let strays = pmu.late_strays();
            if !strays.is_empty() {
                self.gsp.as_mut().unwrap().written_by_gpu(&strays);
            }
        }
        self.time += self.access_takes - 1;
        self.times.push(self.time);
        if let Some((at, address)) = self.stray {
            if at == self.reads_and_writes {
                self.strayed.push(address);
            }
        }
    }

    /// What the real chip needs for this access.
    fn must_be_awake(&self, offset: u32) {
        assert!(self.power, "CHIP STOPS: {offset:#x} without power");
        assert!(
            self.clocks.contains(&304),
            "CHIP STOPS: {offset:#x} without its clock"
        );
        if offset == 0x50_2608 {
            assert!(self.ring_started && self.clocks.contains(&41));
        }
        // The graphics engine, its GPC, and the GPC's end of the ring.
        let resets = matches!(offset, 0x41_a610 | 0x50_2610);
        if matches!(offset, 0x40_0000..0x60_0000 | 0x12_4000..0x12_5000) {
            assert!(self.ring_started && self.clocks.contains(&41));
            let runs = self.engines & 1 << 12 != 0 && self.gpc_held_since.is_none();
            assert!(runs || resets, "CHIP STOPS: {offset:#x} in reset");
            let first = matches!(offset, 0x40_910c | 0x41_a10c);
            assert!(
                !self.was_reset || self.answered == [true; 2] || resets || first,
                "{offset:#x} before FECS and GPCCS answered"
            );
            let clock = self.values.iter().find(|(o, _)| *o == 0x02_0200);
            assert!(
                offset == 0x50_2608 || clock.is_none_or(|(_, v)| v & 3 != 2),
                "CHIP STOPS: {offset:#x} with its clock stopped"
            );
        }
        // Between the two halves of the reset, only what does it.
        if self.engines & 1 << 12 == 0 {
            assert!(resets || offset == 0x600, "{offset:#x} during the reset");
        }
    }

    /// The other end of the channel.
    fn step(&mut self) {
        let ours = self.receive[STATE / 4];
        let next = match (ours, self.send[STATE / 4]) {
            (_, SYNC) => ACK,
            (SYNC, ACK) | (ACK, ACK | ESTABLISHED) => ESTABLISHED,
            _ => ours,
        };
        if next != ours {
            if ours != ACK {
                self.receive[WRITE_COUNT / 4] = 0;
                self.send[READ_COUNT / 4] = 0;
            }
            self.receive[STATE / 4] = next;
            return;
        }
        let sent = self.send[WRITE_COUNT / 4];
        if ours != ESTABLISHED || sent == self.send[READ_COUNT / 4] {
            return;
        }
        let word = |i: usize| self.send[MESSAGE / 4 + i];
        let message = [word(0), word(2), word(3), word(4), word(5)];
        self.send[READ_COUNT / 4] = sent;
        let of_step_6 = self.treat_in_step_6.iter().filter(|_| self.is_step_6);
        let treatment = of_step_6
            .chain(&self.treatments)
            .find(|(number, first, _)| (*number, *first) == (message[0], message[1]))
            .map(|(.., treatment)| *treatment);
        if message[0] == 27 {
            self.temperatures.push(self.time);
        } else {
            self.events.push(Event::Asked(message));
        }
        let is_on = self.clocks.contains(&(message[1] & 0xff_ffff));
        let treatment = treatment.filter(|treatment| match treatment {
            Treatment::RefuseOff(_) => !is_on,
            Treatment::RefuseOn(_) | Treatment::AnswerOn(_) => is_on,
            _ => true,
        });
        let (error, data) = match treatment {
            Some(Treatment::Silent) => return,
            Some(
                Treatment::Refuse(error) | Treatment::RefuseOff(error) | Treatment::RefuseOn(error),
            ) => (error, [0; 2]),
            Some(Treatment::Answer(data) | Treatment::AnswerOn(data)) => (0, data),
            Some(Treatment::Miscount) => {
                self.receive[WRITE_COUNT / 4] += 1;
                (0, [0; 2])
            }
            None => (0, self.obey(message)),
        };
        self.receive[MESSAGE / 4] = error as u32;
        self.receive[MESSAGE / 4 + 2] = data[0];
        self.receive[MESSAGE / 4 + 3] = data[1];
        self.receive[WRITE_COUNT / 4] += 1;
    }

    fn obey(&mut self, [number, first, second, third, fourth]: [u32; 5]) -> [u32; 2] {
        let clock = first & 0xff_ffff;
        let rate_of = |chip: &Self| {
            let found = chip.rates.iter().rev().find(|(c, _)| *c == clock);
            // What our board showed for GPUSYS, and for a GPC clock nobody
            // had set.
            let preset = if matches!(clock, 41 | 236 | 304) {
                918_000_000
            } else {
                204_000_000
            };
            found.map_or(preset, |(_, rate)| *rate)
        };
        match (number, first >> 24) {
            (27, 0) => [40_250, 0],
            (66, 0) if first == 1 => {
                assert_eq!((second, third), (35, 1), "the only power request there is");
                self.power = true;
                [0; 2]
            }
            // Claims "on" whatever the truth is.
            (66, 0) if first == 2 => [1, 0],
            (22, 7) => {
                if matches!(clock, 41 | 236) {
                    self.gpcs_started_at.push((clock, rate_of(self)));
                }
                self.clocks.push(clock);
                [0; 2]
            }
            (22, 6) => [u32::from(self.clocks.contains(&clock)), 0],
            (22, 1) => {
                let mut rate = rate_of(self);
                let age = self.pmu().map(|pmu| pmu.age());
                let later = self.gpc_rate_later;
                if let Some((_, later)) = later.filter(|(at, _)| Some(*at) <= age) {
                    rate = later;
                }
                [rate as u32, (rate >> 32) as u32]
            }
            (22, 2) => {
                let rate = u64::from(fourth) << 32 | u64::from(third);
                self.rates.push((clock, rate));
                [third, fourth]
            }
            (22, 3) => [third, fourth],
            _ => panic!("the power controller got {number} {first:#x}"),
        }
    }
}

/// The real client's channel.
pub struct Wire(Shared);

impl Channel for Wire {
    fn read(&mut self, page: Page, offset: usize) -> u32 {
        let chip = self.0.borrow();
        match page {
            Page::Send => chip.send[offset / 4],
            Page::Receive => chip.receive[offset / 4],
        }
    }
    fn write(&mut self, page: Page, offset: usize, value: u32) {
        let mut chip = self.0.borrow_mut();
        match page {
            Page::Send => chip.send[offset / 4] = value,
            Page::Receive => chip.receive[offset / 4] = value,
        }
    }
    fn barrier(&mut self) {}
    fn ring(&mut self) {}
    fn now(&mut self) -> u64 {
        let mut chip = self.0.borrow_mut();
        chip.time += 1;
        chip.step();
        chip.time
    }
}

pub struct Gpu(Shared);

impl Registers for Gpu {
    fn read(&mut self, offset: u32) -> u32 {
        let mut chip = self.0.borrow_mut();
        chip.count(offset);
        chip.events.push(Event::Read(offset));
        if let Some((_, flags)) = chip.flags_at.take_if(|(at, _)| *at == offset) {
            for i in 0..3 {
                chip.posted[i] |= flags[i];
            }
        }
        let by_a_program = chip.pmu.as_mut().and_then(|pmu| {
            let age = pmu.age();
            pmu.flags_later.take_if(|(at, _)| *at <= age)
        });
        if let Some((_, flags)) = by_a_program {
            for (posted, flags) in chip.posted.iter_mut().zip(flags) {
                *posted |= flags;
            }
        }
        // What was posted arrives before the fence answers.
        for i in 0..3 {
            if offset == [0x12_21fc, 0x12_41fc, 0x12_21fc][i] {
                chip.flags[i] |= chip.posted[i];
                chip.posted[i] = 0;
            }
        }
        chip.reads += 1;
        let slow = chip.slow_register(offset);
        if chip.was_refused() {
            chip.posted[2] |= 4;
        }
        if let Some((_, value)) = chip.bad_read.filter(|(at, _)| *at == chip.reads) {
            chip.posted[2] |= 4 * u32::from(chip.bad_read_is_noted);
            return value;
        }
        let is_step_8 = chip.is_step_8;
        let mut turns = chip.bad_turns.iter();
        if let Some(turn) = turns.position(|(o, _)| is_step_8 && *o == offset) {
            match chip.bad_turns[turn].1.checked_sub(1) {
                Some(left) => chip.bad_turns[turn].1 = left,
                None => {
                    chip.bad_turns.remove(turn);
                    chip.posted[2] |= 4;
                    return 0xbadf_5040;
                }
            }
        }
        if let Some(value) = slow.filter(|_| {
            let mut copy = chip.copy.iter();
            copy.any(|copy| copy.has_instead(offset))
        }) {
            return value;
        }
        if let Some((_, value)) = chip.kept.iter().rev().find(|(o, _)| *o == offset) {
            return *value;
        }
        match slow {
            Some(value) if !chip.values.iter().any(|(o, _)| *o == offset) => value,
            _ => chip.register(offset),
        }
    }
    fn write(&mut self, offset: u32, value: u32) {
        let mut chip = self.0.borrow_mut();
        chip.count(offset);
        chip.events.push(Event::Wrote(offset, value));
        chip.take(offset, value);
        if chip.was_refused() {
            chip.posted[2] |= 4;
        }
    }
}

/// The kernel's side: what `arch/aarch64/src/gpu.rs` does on the board.
pub struct Orin {
    /// The reading stage of `orin-llm-speed-v1` was asked for.
    #[cfg(feature = "orin-rates")]
    pub reads_units: bool,
    /// What step 2 told the board of the units in force.
    #[cfg(feature = "orin-rates")]
    pub units_told: Option<(Option<u32>, Option<u32>)>,
    /// When case 2's minute began and ended, in launches of step 9.
    #[cfg(feature = "orin-rates")]
    pub minutes: Vec<(bool, usize)>,
    pub chip: Shared,
    client: Client<Wire>,
    asked: u64,
    /// Asked between two temperature checks: must stay at one.
    since_boundary: u32,
    pub tree: Vec<u8>,
    pub entries: [u64; window::BLOCKS],
    pub memory: Vec<Memory>,
    pub region: Option<Region>,
    pub high: Option<High>,
    pub window: Option<WeightWindow>,
    pub model: Option<&'static mut dyn Model>,
    /// Which case of step 9, and how long case 2 goes on.
    pub case: Case,
    pub matrix_seconds: u64,
    pub choice: Choice,
    pub kernels: Option<Image<'static>>,
    pub netlist: Option<&'static [u8]>,
    /// The files of step 4, by name.
    pub files: Vec<(&'static str, &'static [u8])>,
    /// Write to this address when the window is mapped.
    pub stray_write: Option<u64>,
    /// Work is told to stop at this time.
    pub stop_at: Option<(u64, Reason)>,
    /// New work is refused from this time on.
    pub refuse_at: Option<(u64, Reason)>,
    /// The most rows of a matrix in step 9.
    pub most_rows: u32,
    /// Time each boundary takes, for the total limits.
    pub boundary_takes: u64,
    /// From this time on.
    pub boundary_slow_from: u64,
    pub boundaries: Vec<u64>,
}

impl Orin {
    pub fn new() -> Self {
        let chip = Rc::new(RefCell::new(Chip {
            time: 5 * SECOND,
            events: Vec::new(),
            treatments: Vec::new(),
            values: Vec::new(),
            ring_busy: 3,
            temperatures: Vec::new(),
            reads_and_writes: 0,
            times: Vec::new(),
            power: false,
            clocks: Vec::new(),
            rates: Vec::new(),
            gpcs_started_at: Vec::new(),
            ring_started: false,
            // Something without a reset, an empty row, the two graphics
            // engines, and a device with two rows.
            devices: Vec::from([
                0x9300_0011,
                0x8000_0000,
                0x0000_0400,
                0,
                0x8000_0020,
                0xc040_000c,
                0x0030_0000,
                0x8001_0021,
                0xc040_0001,
                0x0030_0400,
                0,
                0x9500_0012,
                0x0011_0000,
            ]),
            delays: Delays {
                engine_off: 1,
                engine_on: 2,
                gpc: 1,
                answers: [2, 1],
                data: [3, 0],
                code: [1, 4],
                idle: 2,
                acknowledge: 1,
            },
            engines: 0x5000_1002,
            others_change: 0,
            gpc_held_since: None,
            told: false,
            was_reset: false,
            answered: [false; 2],
            channel_access: 0x100,
            refuse: Vec::new(),
            posted: [0; 3],
            acknowledging: 0,
            refused_address: [0; 2],
            flags: [0; 3],
            flags_at: None,
            flags_by_reset: [0; 3],
            flags_stay: [0; 3],
            keeps_wrong: Vec::new(),
            kept: Vec::new(),
            bad_read: None,
            bad_read_is_noted: false,
            bad_turns: Vec::new(),
            is_step_8: false,
            is_step_9: false,
            reads: 0,
            gsp: None,
            pmu: None,
            is_step_5: false,
            copy: None,
            is_step_6: false,
            engine: None,
            is_step_7: false,
            at_step_7: None,
            at_step_8: None,
            treat_in_step_6: None,
            access_takes: 1,
            line_takes: 0,
            gpc_rate_later: None,
            span: (0, 0),
            cleaned: Vec::new(),
            pages: Vec::new(),
            stray: None,
            strayed: Vec::new(),
            send: [0; 64],
            receive: [0; 64],
        }));
        Self {
            #[cfg(feature = "orin-rates")]
            reads_units: false,
            #[cfg(feature = "orin-rates")]
            units_told: None,
            #[cfg(feature = "orin-rates")]
            minutes: Vec::new(),
            client: Client::new(Wire(chip.clone()), BPMP_LIMIT),
            chip,
            asked: 0,
            since_boundary: 0,
            tree: tree(Some("okay"), "nvidia,ga10b", 0x1700_0000, 0x100_0000),
            entries: [0; window::BLOCKS],
            memory: [
                ("free memory", 0x8000_0000, 0x4_7000_0000),
                ("the kernel", 0x4_7000_0000, 0x4_7020_0000),
            ]
            .map(|(name, start, end)| Memory { name, start, end })
            .to_vec(),
            region: None,
            window: None,
            model: None,
            case: Case::Products,
            matrix_seconds: 60,
            high: None,
            choice: Choice::USUAL,
            kernels: None,
            netlist: None,
            files: Vec::new(),
            stray_write: None,
            stop_at: None,
            refuse_at: None,
            most_rows: 512,
            boundary_takes: 0,
            boundary_slow_from: 0,
            boundaries: Vec::new(),
        }
    }

    /// With all that step 3 needs.
    pub fn ready(region: Region, netlist: &'static [u8]) -> Self {
        let mut board = Self::new();
        board.chip.borrow_mut().span = region.span();
        board.region = Some(region);
        board.netlist = Some(netlist);
        board
    }

    /// The same for step 4. The first file is the netlist.
    pub fn with_files(region: Region, files: &[(&'static str, &'static [u8])]) -> Self {
        let base = region.base();
        let mut board = Self::ready(region, files[0].1);
        board.files = files[1..].to_vec();
        let of_acr = [".text.", ".data.", ".manifest."].map(|part| {
            let found = files.iter().find(|(name, _)| name.contains(part));
            found.unwrap().1
        });
        board.chip.borrow_mut().gsp = Some(Gsp::new(base, of_acr));
        board
    }

    /// The same for step 5.
    pub fn with_programs(region: Region, files: &[(&'static str, &'static [u8])]) -> Self {
        Self::with_files(region, files).with(|chip| {
            chip.pmu = Some(Pmu::new());
            chip.line_takes = 27_000;
        })
    }

    /// The same for step 6.
    pub fn with_copy(region: Region, files: &[(&'static str, &'static [u8])]) -> Self {
        Self::with_programs(region, files).with(|chip| {
            chip.copy = Some(Copy::new());
            chip.devices = DEVICES.to_vec();
            chip.engines = ENGINES;
        })
    }

    /// The same for step 7.
    pub fn with_context(region: Region, files: &[(&'static str, &'static [u8])]) -> Self {
        Self::with_copy(region, files).with(|chip| {
            chip.engine = Some(Engine::new());
            chip.pmu.as_mut().unwrap().masks = [5, 0xa];
        })
    }

    /// Change the chip before the run.
    pub fn with(self, change: impl FnOnce(&mut Chip)) -> Self {
        change(&mut self.chip.borrow_mut());
        self
    }

    pub fn treat(self, number: u32, first: u32, treatment: Treatment) -> Self {
        let treated = (number, first, treatment);
        self.chip.borrow_mut().treatments.push(treated);
        self
    }

    pub fn value(self, offset: u32, value: u32) -> Self {
        self.chip.borrow_mut().values.push((offset, value));
        self
    }

    pub fn ring_busy(self, rounds: u32) -> Self {
        self.chip.borrow_mut().ring_busy = rounds;
        self
    }

    pub fn events(&self) -> Vec<Event> {
        self.chip.borrow().events.clone()
    }

    /// Everything said, one line each.
    pub fn text(&self) -> String {
        let lines: Vec<String> = self
            .events()
            .into_iter()
            .filter_map(|event| match event {
                Event::Said(line) => Some(line),
                Event::Announced(line) => Some(format!(">> {line}")),
                _ => None,
            })
            .collect();
        lines.join("\n")
    }

    /// Requests and register accesses, without words.
    pub fn deeds(&self) -> Vec<Event> {
        self.events()
            .into_iter()
            .filter(|e| {
                !matches!(
                    e,
                    Event::Said(_) | Event::Announced(_) | Event::Flushed | Event::Cleaned(..)
                )
            })
            .collect()
    }
}

#[cfg(feature = "orin-rates")]
std::thread_local! {
    /// How many launches a stage wants as its load before step 10, and how many
    /// of them went well.
    pub static LOAD: core::cell::Cell<(usize, usize)> = const { core::cell::Cell::new((0, 0)) };
}

impl Board for Orin {
    #[cfg(feature = "orin-rates")]
    fn reads_units(&self) -> bool {
        self.reads_units
    }
    #[cfg(feature = "orin-rates")]
    fn units_in_force(&mut self, tpcs_off: Option<u32>, fbps_off: Option<u32>) {
        self.units_told = Some((tpcs_off, fbps_off));
    }
    #[cfg(feature = "orin-rates")]
    fn minute(&mut self, begins: bool) {
        let doorbells = self.chip.borrow().copy.as_ref().unwrap().doorbells;
        self.minutes
            .push((begins, doorbells - 2 - super::matrix_tests::BEFORE));
        if !begins {
            // As long as the kernel's own line.
            self.say(format_args!("power in the minute: {:.<380}", ""));
        }
    }
    #[cfg(feature = "orin-rates")]
    fn raise_with(launch: &mut dyn FnMut() -> Result<(), &'static str>) {
        LOAD.with(|load| {
            let (wanted, _) = load.get();
            let done = (0..wanted).filter(|_| launch().is_ok()).count();
            load.set((wanted, done));
        });
    }

    type Registers = Gpu;
    const WATCH_SECONDS: u64 = WATCH_SECONDS;

    fn device_tree(&self) -> Option<Fdt<'_>> {
        Fdt::new(&self.tree)
    }

    fn ask(&mut self, request: Request) -> Result<[u32; 2], Error> {
        self.since_boundary += 1;
        assert_eq!(
            self.since_boundary, 1,
            "two requests without a look at the temperature between them"
        );
        self.client.request_for_gpu(request)
    }

    fn boundary(&mut self) -> Result<(), Reason> {
        self.since_boundary = 0;
        let now = {
            let mut chip = self.chip.borrow_mut();
            // It may print and take its time, and the GPC is held for 20 us.
            assert_ne!(chip.engines & 1 << 12, 0, "a boundary during the reset");
            if chip.time >= self.boundary_slow_from {
                chip.time += self.boundary_takes;
            }
            chip.time
        };
        self.boundaries.push(now);
        if now - self.asked >= SECOND {
            self.asked = now;
            let _ = self.client.temperature(8);
        }
        match self.stop_at {
            Some((time, reason)) if now >= time => Err(reason),
            _ => Ok(()),
        }
    }

    fn may_begin(&mut self) -> Result<(), Reason> {
        let now = self.now();
        match self.refuse_at {
            Some((time, reason)) if now >= time => Err(reason),
            _ => Ok(()),
        }
    }

    fn changes_now(&mut self) {
        self.chip.borrow_mut().told = true;
    }

    fn look_at_window(&mut self) -> Result<bool, &'static str> {
        window::plan(&self.entries, 0x1700_0000, LIKE).map(|plan| plan == window::Plan::Mapped)
    }

    fn map_window(&mut self, _: &Powered) -> Result<Gpu, &'static str> {
        if let window::Plan::Fill(entries) = window::plan(&self.entries, 0x1700_0000, LIKE)? {
            self.entries = entries;
        }
        if let Some(address) = self.stray_write {
            self.chip.borrow_mut().strayed.push(address);
        }
        self.chip.borrow_mut().events.push(Event::Mapped);
        Ok(Gpu(self.chip.clone()))
    }

    fn memory(&self, index: usize) -> Option<Memory> {
        self.memory.get(index).copied()
    }

    fn region(&mut self) -> Option<&mut Region> {
        self.region.as_mut()
    }

    fn kernels(&self) -> Option<Image<'static>> {
        self.kernels
    }

    fn most_rows(&self) -> u32 {
        self.most_rows
    }

    fn matrix_case(&self) -> Case {
        self.case
    }

    fn matrix_seconds(&self) -> u64 {
        self.matrix_seconds
    }

    fn window(&mut self) -> Option<&mut WeightWindow> {
        self.window.as_mut()
    }

    fn model_bytes(&self) -> Option<usize> {
        self.model.as_ref().map(|model| model.bytes())
    }

    fn model(&mut self) -> Option<&'static mut dyn Model> {
        self.model.take()
    }

    fn choice(&self) -> Choice {
        self.choice
    }

    fn high(&mut self) -> Option<&mut High> {
        self.high.as_mut()
    }

    fn clean_and_invalidate(&mut self, memory: Ours) {
        let mut chip = self.chip.borrow_mut();
        let (start, length) = (memory.start(), memory.length());
        chip.events.push(Event::Cleaned(start, length));
        chip.cleaned.push((start, length));
        let by_the_pmu = chip.pmu.as_mut().is_some_and(|pmu| pmu.seen(start, length));
        let time = chip.time;
        if let Some(copy) = chip.copy() {
            if by_the_pmu {
                copy.not_by_the_cpu(start, length);
            }
            copy.seen(start, length, time);
        }
        // Only now does the CPU see what the GPU did.
        chip.strayed.retain(|address| {
            let seen = (start..start + length).contains(address);
            if seen {
                // SAFETY: the test chose a byte in a guard band of its own.
                unsafe { *(*address as *mut u8) ^= 1 };
            }
            !seen
        });
    }

    fn firmware(&self, name: &str) -> Option<&'static [u8]> {
        if name == "NETC_img_prod_encrypted.bin" {
            return self.netlist;
        }
        let found = self.files.iter().find(|(known, _)| *known == name);
        found.map(|(_, file)| *file)
    }

    fn now(&mut self) -> u64 {
        let mut chip = self.chip.borrow_mut();
        chip.time += 1;
        chip.time
    }

    fn frequency(&self) -> u64 {
        SECOND
    }

    fn idle(&mut self) {
        self.chip.borrow_mut().time += SECOND / 1000;
    }

    fn flush(&mut self) {
        self.chip.borrow_mut().events.push(Event::Flushed);
    }

    fn say_next(&mut self, line: fmt::Arguments<'_>) {
        let line = Event::Announced(line.to_string());
        let mut chip = self.chip.borrow_mut();
        chip.time += chip.line_takes;
        chip.events.push(line);
    }

    fn say(&mut self, line: fmt::Arguments<'_>) {
        let mut chip = self.chip.borrow_mut();
        let line = line.to_string();
        chip.is_step_5 |= line.starts_with("GPU step 5: ");
        chip.is_step_6 |= line.starts_with("GPU step 6: ");
        chip.is_step_8 |= line.starts_with("GPU step 8: ");
        chip.is_step_9 |= line.starts_with("GPU step 9: ");
        if line.starts_with("GPU step 7: ") && !chip.is_step_7 {
            chip.is_step_7 = true;
            chip.copy.as_mut().unwrap().begin_graphics();
            if let Some(window) = &self.window {
                // All of it has gone to memory, part by part.
                let (start, end) = window.span();
                let (mut at, end) = (start + 0x1_0000, end - 0x1_0000);
                let weights = (at, end - at);
                for (start, length) in &chip.cleaned {
                    if *start == at && at < end {
                        at += length;
                    }
                }
                if at == end {
                    chip.copy.as_mut().unwrap().weights = weights;
                }
            }
            if let Some(programs) = chip.at_step_8.take() {
                chip.copy.as_mut().unwrap().kernels.programs = programs;
            }
            if let Some(change) = chip.at_step_7.take() {
                change(&mut chip);
            }
        }
        let line = Event::Said(line);
        chip.time += chip.line_takes;
        chip.events.push(line);
    }
}

/// A 2 MiB block of device memory at its own address: accessed, not to be
/// executed, attribute index 0.
pub const LIKE: u64 = 0x0060_0000_0320_0401;

/// A device tree like the Orin's: the GPU below a bus with `ranges`.
pub fn tree(status: Option<&str>, compatible: &str, base: u64, size: u64) -> Vec<u8> {
    const NAMES: &[&str] = &[
        "#address-cells",
        "#size-cells",
        "ranges",
        "compatible",
        "reg",
        "status",
    ];
    let mut strings = Vec::new();
    let mut offsets = Vec::new();
    for name in NAMES {
        offsets.push(strings.len() as u32);
        strings.extend_from_slice(name.as_bytes());
        strings.push(0);
    }
    let mut words = Vec::new();
    let push = |words: &mut Vec<u8>, word: u32| words.extend_from_slice(&word.to_be_bytes());
    let pad = |words: &mut Vec<u8>| {
        while !words.len().is_multiple_of(4) {
            words.push(0);
        }
    };
    let begin = |words: &mut Vec<u8>, name: &str| {
        push(words, 1);
        words.extend_from_slice(name.as_bytes());
        words.push(0);
        pad(words);
    };
    let property = |words: &mut Vec<u8>, name: &str, value: &[u8]| {
        push(words, 3);
        push(words, value.len() as u32);
        push(
            words,
            offsets[NAMES.iter().position(|n| *n == name).unwrap()],
        );
        words.extend_from_slice(value);
        pad(words);
    };
    let cells = |words: &mut Vec<u8>| {
        property(words, "#address-cells", &2u32.to_be_bytes());
        property(words, "#size-cells", &2u32.to_be_bytes());
    };
    let text = |text: &str| [text.as_bytes(), &[0]].concat();

    begin(&mut words, "");
    cells(&mut words);
    begin(&mut words, "bus@0");
    cells(&mut words);
    property(&mut words, "ranges", &[]);
    begin(&mut words, "gpu@17000000");
    property(&mut words, "compatible", &text(compatible));
    let reg = [
        base.to_be_bytes(),
        size.to_be_bytes(),
        0x1800_0000u64.to_be_bytes(),
        0x100_0000u64.to_be_bytes(),
    ];
    property(&mut words, "reg", &reg.concat());
    if let Some(status) = status {
        property(&mut words, "status", &text(status));
    }
    for _ in 0..3 {
        push(&mut words, 2);
    }
    push(&mut words, 9);

    let structure = 40;
    let names = structure + words.len() as u32;
    let total = names + strings.len() as u32;
    let mut blob = Vec::new();
    for word in [0xD00D_FEED, total, structure, names, structure, 17, 16, 0] {
        push(&mut blob, word);
    }
    blob.resize(structure as usize, 0);
    blob.extend(words);
    blob.extend(strings);
    blob
}
