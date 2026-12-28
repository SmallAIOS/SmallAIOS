// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! A pretend Orin for the tests: power controller, GPU registers and page
//! table entries, with faults on request. Written from the documents and not
//! with the driver's constants, so that a wrong one shows.
//!
//! The power controller sits behind the kernel's real client, which the
//! simulated temperature monitor shares. Touching a register without its
//! power or clock panics, as the real chip would stop.

use alloc::{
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
use super::region::Region;
use super::steps::{Board, Memory};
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
    power: bool,
    clocks: Vec<u32>,
    rates: Vec<(u32, u64)>,
    /// GPC clocks, and the rate each had when it was switched on.
    pub gpcs_started_at: Vec<(u32, u64)>,
    ring_started: bool,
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
            0x12_0058 => 0,
            0x50_2608 => 4,
            // 0x4_7f00_0000 and 0x7e0000 more, in units of 4 KiB, from bit 4.
            0x1f_a81c => 0x47_f000 << 4,
            0x1f_a820 => 0x47_f7e0 << 4,
            other => panic!("register {other:#x} is not known to the simulator"),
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
        let treatment = self
            .treatments
            .iter()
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
            // What our board showed for a GPC clock nobody had set.
            let preset = if matches!(clock, 41 | 236) {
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
                let rate = rate_of(self);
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
        chip.must_be_awake(offset);
        chip.events.push(Event::Read(offset));
        chip.reads_and_writes += 1;
        if offset == 0x12_004c && !chip.values.iter().any(|(o, _)| *o == offset) {
            assert!(chip.ring_started);
            if chip.ring_busy > 0 {
                chip.ring_busy -= u32::from(chip.ring_busy != u32::MAX);
                return 4;
            }
            return 0;
        }
        chip.register(offset)
    }
    fn write(&mut self, offset: u32, value: u32) {
        let mut chip = self.0.borrow_mut();
        chip.must_be_awake(offset);
        chip.events.push(Event::Wrote(offset, value));
        chip.reads_and_writes += 1;
        match (offset, value) {
            (0xb8_1610, 0xffff_ffff) => {}
            (0x12_004c, 4) => chip.ring_started = true,
            _ => panic!("nothing may write {value:#x} to {offset:#x}"),
        }
    }
}

/// The kernel's side: what `arch/aarch64/src/gpu.rs` does on the board.
pub struct Orin {
    pub chip: Shared,
    client: Client<Wire>,
    asked: u64,
    /// Asked between two temperature checks: must stay at one.
    since_boundary: u32,
    pub tree: Vec<u8>,
    pub entries: [u64; window::BLOCKS],
    pub memory: Vec<Memory>,
    pub region: Option<Region>,
    /// Write to this address when the window is mapped.
    pub stray_write: Option<u64>,
    /// Work is told to stop at this time.
    pub stop_at: Option<(u64, Reason)>,
    /// New work is refused from this time on.
    pub refuse_at: Option<(u64, Reason)>,
    /// Time each boundary takes, for the total limits.
    pub boundary_takes: u64,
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
            power: false,
            clocks: Vec::new(),
            rates: Vec::new(),
            gpcs_started_at: Vec::new(),
            ring_started: false,
            send: [0; 64],
            receive: [0; 64],
        }));
        Self {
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
            stray_write: None,
            stop_at: None,
            refuse_at: None,
            boundary_takes: 0,
            boundaries: Vec::new(),
        }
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
            .filter(|e| !matches!(e, Event::Said(_) | Event::Announced(_) | Event::Flushed))
            .collect()
    }
}

impl Board for Orin {
    type Registers = Gpu;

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
            chip.time += self.boundary_takes;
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

    fn look_at_window(&mut self) -> Result<bool, &'static str> {
        window::plan(&self.entries, 0x1700_0000, LIKE).map(|plan| plan == window::Plan::Mapped)
    }

    fn map_window(&mut self, _: &Powered) -> Result<Gpu, &'static str> {
        if let window::Plan::Fill(entries) = window::plan(&self.entries, 0x1700_0000, LIKE)? {
            self.entries = entries;
        }
        if let Some(address) = self.stray_write {
            // SAFETY: the test chose a byte in a guard band of its own.
            unsafe { *(address as *mut u8) ^= 1 };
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

    fn firmware(&self, _: &str) -> Option<&'static [u8]> {
        None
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
        self.chip.borrow_mut().events.push(line);
    }

    fn say(&mut self, line: fmt::Arguments<'_>) {
        let line = Event::Said(line.to_string());
        self.chip.borrow_mut().events.push(line);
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
