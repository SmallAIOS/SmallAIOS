// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The host and the copy engine of the pretend Orin: part of `simulator.rs`,
//! and like that one written from the documents and not with the driver's
//! constants.
//!
//! It sees memory only as the CPU has cleaned it, line by line, and the CPU
//! sees what it writes only after it has forgotten its own copy. It finds the
//! channel through the runlist, walks the page tables itself, and does what
//! the commands say.
//!
//! It panics at whatever a driver must never do: a copy engine asked while it
//! is in reset, the graphics engine put into reset, a runlist, PBDMA or channel
//! that is not ours, a submit before the GPU has forgotten old page tables or
//! knows BAR2, a doorbell before the channel is enabled, a second channel, a
//! change of memory that the chip is using, a channel forgotten before it was
//! taken off.
//!
//! From step 7 on the same host serves the graphics engine's runlist instead,
//! and `context_simulator.rs` has the engine. Then nobody may touch the copy
//! engine's runlist, PBDMA and channel any more.

use alloc::{collections::BTreeMap, vec::Vec};

use super::vector_simulator::{Fault, Kernels, Part};

/// Microseconds.
type After = u64;
pub const EVER: u64 = u64::MAX;

/// Registers of our runlist, PBDMA and channel, and of the copy engine.
pub const L: u32 = 0xc0_0400;
pub const P: u32 = 0x4_1000;
pub const P2: u32 = 0x4_1800;
pub const C: u32 = 0xc2_2004;
pub const CE: u32 = 0x10_4500;
const TOKEN: u32 = 0x1_0001;
/// The same of the graphics engine.
pub const L0: u32 = 0xc0_0000;
pub const P0: u32 = 0x4_0000;
pub const C0: u32 = 0xc2_0004;
/// What our board said about them, where it is not 0.
const GRAPHICS: [(u32, u32); 15] = [
    (L, 0x410),
    (L + 0x04, 0xc2_000b),
    (L + 0x10, 0x8004_0000),
    (L + 0x14, 0x8004_0801),
    (L + 0x28, 0x64),
    (L + 0x54, 0xef8a),
    (L + 0x108, 0x300),
    (L + 0x200, 0x02f1_06d0),
    (L + 0x220, 0x803f_ffff),
    (L + 0x300, 0x7ff),
    (P + 0x15c, 0x02d5_06ed),
    (P + 0xc0, 0x5_2aec),
    (P + 0xc8, 0x43_0380),
    (P + 0xd0, 0x47_3fdc),
    (P + 0xac, 0),
];
/// The same of the copy engine's runlist and PBDMA.
const COPY: [(u32, u32); 9] = [
    (L, 0x410),
    (L + 0x08, 0x1_0000),
    (L + 0x10, 0x8004_1002),
    (L + 0x54, 0xef8a),
    (L + 0x108, 0x300),
    (L + 0x200, 0x0579_04b6),
    (L + 0x220, 0x803f_ffff),
    (L + 0x300, 0x7ff),
    (P + 0x15c, 0x05b5_01bc),
];
/// The bits of the four copy engines in 0x600, and of ours. Bit 1 is graphics
/// engine 1, which is in reset on our board and must stay there.
pub const RESETS: u32 = 0x3c;
pub const OURS: u32 = 1 << 4;
/// What 0x600 reads before step 6.
pub const ENGINES: u32 = 0x1000;

/// The device table of our board, as it was printed on 2026-12-29: two graphics
/// engines, the second with a runlist of its own; four copy engines, two of
/// which have runlists of their own; one device without an engine.
pub const DEVICES: [u32; 20] = [
    0x8000_0040,
    0xc040_000c,
    0x00c0_0000,
    0x8001_0040,
    0xc040_0001,
    0x00c0_0c00,
    0x9300_000f,
    0xc010_4002,
    0x00c0_0001,
    0x9301_0010,
    0xc010_4003,
    0x00c0_0002,
    0x9302_0011,
    0xc010_4004,
    0x00c0_0400,
    0x9303_0012,
    0xc010_4005,
    0x00c0_0800,
    0x9400_0002,
    0x0011_0000,
];

/// Places in the memory of the channel, for changes that nobody asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// With the bands before them.
    Source,
    Target,
    Buffer,
    User,
    Ring,
    Commands,
    Marks,
    Instance,
    Bar2,
    Runlist,
    Tables,
    TablesOfBar2,
    /// An address in memory.
    Memory(u64),
    /// What the channel sees there.
    Seen(u64),
}

/// How the copy engine reads the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reads {
    /// What the CPU has cleaned.
    Memory,
    /// What the CPU has, cleaned or not: these lines of each two.
    Caches([bool; 2]),
    /// Addresses only up to this bit.
    Cut(u32),
}

pub struct Copy {
    /// When after the doorbell each mark comes, and which bits of it are wrong.
    pub marks: [(After, u32); 2],
    /// When the copy is done, and how many bytes of it.
    pub copied: (After, usize),
    pub reads: Reads,
    /// Changes of memory: after which doorbell (0, 1) and when, where, and
    /// which bits of a byte.
    pub strays: Vec<(usize, After, Place, usize, u8)>,
    /// The same after the channel was taken off: words that are written.
    pub on_save: Vec<(Place, usize, u32)>,
    /// Bits that come in a register: after which doorbell, when, where. They
    /// stay until they are written back.
    pub events: Vec<(usize, After, u32, u32)>,
    /// Registers that read so in step 6, and those that do after the submit.
    pub values: Vec<(u32, u32)>,
    pub after_submit: Vec<(u32, u32)>,
    /// Registers that read with these bits changed once they were written.
    pub stays: Vec<(u32, u32)>,
    /// Writes to these leave an error flag.
    pub refuse: Vec<u32>,
    /// Registers that do not answer any more once they were written.
    pub mute: Vec<u32>,
    /// Where the table of our channel is.
    pub table: u32,
    /// How long bits that follow other registers still show what was before.
    pub lag: After,
    cleared: Option<u64>,
    quiet: BTreeMap<u32, u64>,
    written: Vec<u32>,
    /// How often 0x600 reads wrong after a write.
    pub engines_late: u32,
    /// Which bits of it never change.
    pub engines_stuck: u32,
    /// What 0x100c80 reads after so many times that the GPU was told to forget.
    pub mmu: [u32; 3],
    /// Bits of an event that comes with the preempt.
    pub at_preempt: Option<(u32, u32)>,
    /// How often BAR2 reads as busy.
    pub bar2_busy: u32,
    /// When a submit is done.
    pub submitted: After,
    /// When the PBDMA, and the engine, let go after the preempt.
    pub leaves: [After; 2],
    /// Instead of "loaded", how both read meanwhile.
    pub state: u32,
    /// "No valid context" comes back until the methods are thrown away, or
    /// until the PBDMA is told that there are contexts.
    pub context: Option<Context>,
    /// The engine stands still when asked.
    pub holds: bool,

    /// Step 7: the graphics engine's runlist.
    graphics: bool,
    /// FECS has saved the first image, so a channel may have its copy.
    pub is_saved: bool,
    /// The compute class is refused on its subchannel.
    pub refuses_class: bool,
    /// Step 8.
    pub kernels: Kernels,
    /// The CPU may not change this memory: start and length.
    pub guarded: Vec<(u64, u64)>,

    pub doorbells: usize,
    pub submits: Vec<u32>,
    pub written_to_stop: Vec<(u32, u32)>,
    pub now: u64,
    reset: Reset,
    forgotten: Vec<u64>,
    root: u32,
    bar2: u32,
    list: [u32; 2],
    channel: Option<Known>,
    submitted_at: u64,
    enabled: bool,
    get: u32,
    work: Vec<(u64, Work)>,
    kept: BTreeMap<u32, u32>,
    /// Bits of events, by register.
    raised: BTreeMap<u32, u32>,
    preempted: Option<u64>,
    left: [bool; 2],
    saved: bool,
    methods: BTreeMap<(u32, u32), u32>,
    /// Memory as the GPU sees it, in lines of 64 bytes, and as the CPU saw it
    /// last.
    memory: BTreeMap<u64, [u8; 64]>,
    seen: BTreeMap<u64, [u8; 64]>,
    /// Lines as they were before the CPU has changed them in step 7 or later,
    /// and how many doorbells were rung by then.
    before: BTreeMap<u64, (usize, [u8; 64])>,
    /// Memory that was cleaned before step 6 and that nobody may write: start
    /// and length. Hundreds of megabytes, so its lines are not kept.
    pub weights: (u64, u64),
    refused: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Context {
    NeedsMethods,
    NeedsTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Reset {
    Before,
    In,
    Out,
}

#[derive(Debug, Clone, Copy)]
struct Known {
    instance: u64,
    user: u64,
    runlist: u64,
}

#[derive(Debug, Clone, Copy)]
pub enum Work {
    Mark(u64, u32),
    /// The mark of a launch, with the time or without it, and one word of a
    /// kernel's.
    Report(u64, u32, bool),
    Word(u64, u32),
    /// From, to, bytes.
    Copy(u64, u64, usize),
    Change(u64, u8),
    Raise(u32, u32),
}

impl Copy {
    pub fn new() -> Self {
        Self {
            marks: [(300, 0), (900, 0)],
            copied: (500, 0x1_0000),
            reads: Reads::Memory,
            strays: Vec::new(),
            on_save: Vec::new(),
            events: Vec::new(),
            values: Vec::new(),
            after_submit: Vec::new(),
            stays: Vec::new(),
            refuse: Vec::new(),
            mute: Vec::new(),
            table: 0xc2_2000,
            lag: 200,
            cleared: None,
            quiet: BTreeMap::new(),
            written: Vec::new(),
            engines_late: 2,
            engines_stuck: 0,
            mmu: [0x0201_8001; 3],
            at_preempt: None,
            bar2_busy: 1,
            submitted: 150,
            leaves: [40, 90],
            state: 1,
            context: None,
            holds: true,
            graphics: false,
            is_saved: false,
            refuses_class: false,
            guarded: Vec::new(),
            kernels: Kernels::new(),
            doorbells: 0,
            submits: Vec::new(),
            written_to_stop: Vec::new(),
            now: 0,
            reset: Reset::Before,
            forgotten: Vec::new(),
            root: 0,
            bar2: 0,
            list: [0; 2],
            channel: None,
            submitted_at: 0,
            enabled: false,
            get: 0,
            work: Vec::new(),
            kept: BTreeMap::new(),
            // What the resets of a cold start may leave. Our board had nothing.
            raised: [(P + 0x108, 1 << 24), (L + 0x100, 0x330)].into(),
            preempted: None,
            left: [false; 2],
            saved: false,
            methods: BTreeMap::new(),
            memory: BTreeMap::new(),
            seen: BTreeMap::new(),
            before: BTreeMap::new(),
            weights: (0, 0),
            refused: false,
        }
    }

    /// Bits of events from before step 6.
    pub fn raise(&mut self, register: u32, bits: u32) {
        let register = self.own(register);
        *self.raised.entry(register).or_default() |= bits;
    }

    /// Step 7 begins. Memory stays, and BAR2.
    pub fn begin_graphics(&mut self) {
        assert!(self.submits.is_empty() || self.submits == [2, 0]);
        let new = Self::new();
        *self = Self {
            graphics: true,
            marks: [(100, 0), (700, 0)],
            submitted: 1,
            leaves: [2, 5],
            now: self.now,
            reset: self.reset,
            forgotten: core::mem::take(&mut self.forgotten),
            mmu: self.mmu,
            root: self.root,
            bar2: self.bar2,
            bar2_busy: 0,
            engines_late: 0,
            memory: core::mem::take(&mut self.memory),
            seen: core::mem::take(&mut self.seen),
            raised: BTreeMap::new(),
            ..new
        };
    }

    pub fn has_forgotten(&self, root: u64) -> bool {
        self.forgotten.contains(&root)
    }

    /// The registers of the runlist, PBDMA and channel that serve now, by the
    /// names that this file has for them.
    fn own(&self, offset: u32) -> u32 {
        if !self.graphics {
            return offset;
        }
        match offset {
            0xc0_0400..0xc0_0800 | 0x4_1000..0x4_2000 | 0xc2_2000..0xc2_4000 => {
                panic!("{offset:#x} of the copy engine in step 7")
            }
            0x10_4000..0x10_5000 | 0x2_2444 => panic!("{offset:#x} in step 7"),
            0xc0_0c00..0xc0_1000 => panic!("{offset:#x} of graphics engine 1"),
            L0..0xc0_0400 => offset - L0 + L,
            P0..0x4_1000 => offset - P0 + P,
            C0 => C,
            0xc2_0000..0xc2_0800 => panic!("{offset:#x} is another channel"),
            _ => offset,
        }
    }

    /// Bits that change in a register once it was written.
    pub fn stays(&self, raw: u32) -> u32 {
        let mut stays = self.stays.iter().filter(|(o, _)| *o == raw);
        let bits = stays.next().map_or(0, |(_, bits)| *bits);
        if self.written.contains(&raw) {
            bits
        } else {
            0
        }
    }

    /// Whether [`Copy::instead`] has a say.
    pub fn has_instead(&self, raw: u32) -> bool {
        let mut values = self.values.iter().chain(&self.after_submit);
        self.graphics
            && (values.any(|(o, _)| *o == raw)
                || self.mute.contains(&raw)
                || self.kernels.silent.contains(&raw))
    }

    pub fn raised(&self, offset: u32) -> u32 {
        self.raised.get(&offset).copied().unwrap_or(0)
    }

    /// What a register reads instead of what a good chip says.
    fn instead(&mut self, offset: u32) -> Option<u32> {
        let is_silent = self.doorbells > 2 && self.kernels.silent.contains(&offset);
        if is_silent || self.mute.contains(&offset) && self.written.contains(&offset) {
            self.refused = true;
            return Some(0xbadf_5040);
        }
        let after = self
            .after_submit
            .iter()
            .filter(|_| !self.submits.is_empty());
        let mut all = after.chain(&self.values);
        let (_, value) = *all.find(|(o, _)| *o == offset)?;
        self.refused |= matches!(value >> 16, 0xbadf | 0xbad0 | 0xffff);
        Some(value)
    }

    pub fn was_refused(&mut self) -> bool {
        core::mem::take(&mut self.refused)
    }

    pub fn is_in_reset(&self) -> bool {
        self.reset == Reset::In
    }

    // Memory.

    /// What is new in this memory was written by the PMU.
    pub fn not_by_the_cpu(&mut self, start: u64, length: u64) {
        self.seen
            .retain(|line, _| !(start..start + length).contains(line));
    }

    /// The CPU cleans and forgets this memory.
    pub fn seen(&mut self, start: u64, length: u64, now: u64) {
        self.go_on(now);
        assert_eq!((start % 64, length % 64), (0, 0));
        // Of the large parts, which nobody was given, only what is known.
        let (weights, bytes) = self.weights;
        let is_weights = (weights..weights + bytes).contains(&start);
        let all: Vec<u64> = if length > 0x20_0000 || is_weights {
            let known = self.memory.range(start..start + length);
            known.map(|(line, _)| *line).collect()
        } else {
            (start..start + length).step_by(64).collect()
        };
        // Most of them are as both sides know them. Hundreds of launches look at
        // the same memory, so this is quick.
        let mut seen = self.seen.range(start..start + length).peekable();
        let mut memory = self.memory.range(start..start + length).peekable();
        let mut is_known = |line: &u64| {
            while seen.next_if(|(at, _)| *at < line).is_some() {}
            while memory.next_if(|(at, _)| *at < line).is_some() {}
            let seen = seen.next_if(|(at, _)| *at == line);
            // SAFETY: a line of the test's own memory, which it cleans.
            let cpu = unsafe { (*line as *const [u8; 64]).read_volatile() };
            seen == memory.next_if(|(at, _)| *at == line)
                && seen.is_some_and(|(_, old)| *old == cpu)
        };
        let changed: Vec<u64> = all.into_iter().filter(|line| !is_known(line)).collect();
        for line in changed {
            // SAFETY: a line of the test's own memory, which it cleans.
            let mut cpu = unsafe { (line as *const [u8; 64]).read_volatile() };
            let before = self.seen.get(&line);
            if before != Some(&cpu) {
                if let Some(before) = before.copied() {
                    self.may_change(line, &cpu);
                    if self.graphics {
                        self.before.insert(line, (self.doorbells, before));
                    }
                }
                self.memory.insert(line, cpu);
            }
            cpu = self.memory[&line];
            self.seen.insert(line, cpu);
            // SAFETY: the same.
            unsafe { (line as *mut [u8; 64]).write_volatile(cpu) };
        }
    }

    /// After the submit the CPU writes only its word of the shared page, and
    /// the source.
    fn may_change(&self, line: u64, new: &[u8; 64]) {
        let mut guarded = self.guarded.iter();
        assert!(
            !guarded.any(|(start, length)| (*start..start + length).contains(&line)),
            "the CPU changes {line:#x}, which FECS uses"
        );
        let Some(known) = self.channel else { return };
        let inside = |start: u64, length: u64| (start..start + length).contains(&line);
        if inside(known.user, 512) {
            assert_eq!(line, known.user + 128, "not the ring's line");
            let old = self.memory[&line];
            for at in (0..64).filter(|at| !(12..16).contains(at)) {
                assert_eq!(
                    new[at], old[at],
                    "the CPU wrote over what the chip had written, or beside its word"
                );
            }
            return;
        }
        if self.graphics {
            assert!(
                self.may_change_for_a_launch(line, new),
                "{line:#x} was changed while the chip knows the channel"
            );
            return;
        }
        let source = self.walk(self.root_of(known), 0x44_0000).map(|(m, _)| m);
        assert!(
            source.is_some_and(|source| inside(source + 0x1_0000, 0x1_0000)),
            "{line:#x} was changed while the chip knows the channel"
        );
    }

    pub fn memory_line(&self, line: u64) -> [u8; 64] {
        let (weights, bytes) = self.weights;
        if (weights..weights + bytes).contains(&line) && !self.memory.contains_key(&line) {
            // SAFETY: the test's own memory, which was cleaned and not written
            // since.
            return unsafe { (line as *const [u8; 64]).read_volatile() };
        }
        self.memory[&line]
    }

    /// A word as it was before the CPU has changed its line for the launch whose
    /// doorbell was rung last.
    pub fn word_before(&self, address: u64) -> u32 {
        let line = match self.before.get(&(address / 64 * 64)) {
            Some((bells, line)) if bells + 1 == self.doorbells => line,
            _ => return self.word(address),
        };
        let at = (address % 64) as usize;
        u32::from_le_bytes(line[at..at + 4].try_into().unwrap())
    }

    /// What was last given to this method on the engine's subchannel.
    pub fn method_value(&self, method: u32) -> Option<u32> {
        self.methods.get(&(1, method)).copied()
    }

    /// Where the channel sees this, read-only or not.
    pub fn walk_ours(&self, place: u64) -> u64 {
        self.shown(place, false)
    }

    pub fn word(&self, address: u64) -> u32 {
        let line = self.memory.get(&(address / 64 * 64));
        let line = line.unwrap_or_else(|| panic!("{address:#x} was not cleaned"));
        let at = (address % 64) as usize;
        u32::from_le_bytes(line[at..at + 4].try_into().unwrap())
    }

    pub fn long(&self, address: u64) -> u64 {
        u64::from(self.word(address + 4)) << 32 | u64::from(self.word(address))
    }

    pub fn write_byte(&mut self, address: u64, change: impl FnOnce(u8) -> u8) {
        let number = address / 64 * 64;
        let line = self.memory.entry(number).or_insert_with(|| {
            // SAFETY: only tests say where something is changed, and choose
            // their own memory.
            let line = unsafe { (number as *const [u8; 64]).read_volatile() };
            // The CPU has not changed it, and has not seen this either.
            self.seen.insert(number, line);
            line
        });
        let byte = &mut line[(address % 64) as usize];
        *byte = change(*byte);
    }

    pub fn write_word(&mut self, address: u64, word: u32) {
        for (at, byte) in (address..).zip(word.to_le_bytes()) {
            self.write_byte(at, |_| byte);
        }
    }

    /// Five levels, each with its lowest bit, entries and their size. Returns
    /// the memory and whether it may be written.
    pub fn walk(&self, root: u64, place: u64) -> Option<(u64, bool)> {
        let levels = [
            (47, 4, 8),
            (38, 512, 8),
            (29, 512, 8),
            (21, 256, 16),
            (12, 512, 8),
        ];
        let mut table = root;
        for (shift, entries, bytes) in levels {
            let number = place >> shift & (entries - 1);
            let entry = self.long(table + number * bytes + bytes - 8);
            if entry & 0b110 != 0b110 {
                return None;
            }
            let memory = (entry >> 8 & 0x1ff_ffff) << 12;
            if shift == 12 {
                assert_eq!(entry & 1, 1, "an entry that is not valid");
                return Some((memory | place & 0xfff, entry & 0x40 == 0));
            }
            assert_eq!(entry & 1, 0);
            table = memory;
        }
        None
    }

    fn root_of(&self, known: Known) -> u64 {
        self.long(known.instance + 0x200) >> 12 << 12
    }

    pub fn shown(&self, place: u64, write: bool) -> u64 {
        let known = self.channel.expect("no channel");
        let found = self.walk(self.root_of(known), place);
        let (memory, may_write) = found.unwrap_or_else(|| panic!("nothing at {place:#x}"));
        assert!(may_write || !write, "{place:#x} is read-only");
        memory
    }

    fn find(&self, place: Place) -> u64 {
        let known = || self.channel.expect("no channel");
        match place {
            Place::Source => self.shown(0x44_0000, false),
            Place::Target => self.shown(0x48_0000, true),
            Place::Ring => self.shown(0x40_0000, false),
            Place::Commands => self.shown(0x41_0000, false),
            Place::Marks => self.shown(0x42_0000, true),
            Place::Buffer => {
                let block = u64::from(self.bar2 & 0x0fff_ffff) << 12;
                let root = self.long(block + 0x200) >> 12 << 12;
                self.walk(root, 0x20_0000).expect("no method buffer").0
            }
            Place::User => known().user,
            Place::Instance => known().instance,
            Place::Runlist => known().runlist,
            Place::Bar2 => u64::from(self.bar2 & 0x0fff_ffff) << 12,
            Place::Tables => self.root_of(known()),
            Place::TablesOfBar2 => {
                self.long((u64::from(self.bar2 & 0x0fff_ffff) << 12) + 0x200) >> 12 << 12
            }
            Place::Memory(address) => address,
            Place::Seen(place) => self.shown(place, true),
        }
    }

    // Work.

    pub fn go_on(&mut self, now: u64) {
        self.now = now;
        self.work.sort_by_key(|(at, _)| *at);
        while self.work.first().is_some_and(|(at, _)| *at <= now) {
            match self.work.remove(0).1 {
                // An engine in reset writes nothing.
                _ if self.reset != Reset::Out => {}
                Work::Mark(address, number) => self.write_word(address, number),
                Work::Report(address, number, is_silent) => {
                    let time = if is_silent { 0 } else { now * 1000 };
                    self.write_word(address + 8, time as u32);
                    self.write_word(address + 12, (time >> 32) as u32);
                    self.write_word(address, number);
                    self.kernels.is_marked();
                }
                Work::Word(address, word) => self.write_word(address, word),
                Work::Copy(from, to, bytes) => self.copy(from, to, bytes),
                Work::Change(address, bits) => self.write_byte(address, |byte| byte ^ bits),
                Work::Raise(register, bits) => {
                    *self.raised.entry(register).or_default() |= bits;
                }
            }
        }
        if let Some(at) = self.preempted {
            // An event that waits keeps the PBDMA from letting go.
            let waits = [P + 0x108, P + 0x148]
                .iter()
                .any(|event| self.raised.get(event).is_some_and(|bits| *bits != 0));
            self.left[0] |= !waits && now - at >= self.leaves[0];
            // It waits for the end of a kernel.
            let runs = self.kernel_runs();
            self.left[1] |= !runs && self.left[0] && now - at >= self.leaves[1];
            if self.left == [true; 2] && !self.saved {
                self.saved = true;
                self.save();
            }
        }
    }

    /// The chip writes the state of the channel to its two pages.
    fn save(&mut self) {
        let known = self.channel.unwrap();
        if self.graphics {
            // FECS writes the engine's state to the channel's image, and
            // something to its header.
            for (place, word) in [(0x810_00f4, 1), (0x810_4320, 77), (0x800_0070, 3)] {
                self.write_word(self.shown(place, true), word);
            }
        }
        for at in [0x08, 0x48, 0x1fc] {
            self.write_word(known.instance + at, 0x1234_5678);
        }
        for word in [16, 17, 18, 19, 22, 23, 24] {
            self.write_word(known.user + word * 4, 0x41_0000 + word as u32);
        }
        self.write_word(known.user + 0x88, self.get);
        for (place, at, word) in core::mem::take(&mut self.on_save) {
            self.write_word(self.find(place) + at as u64, word);
        }
    }

    fn copy(&mut self, from: u64, to: u64, bytes: usize) {
        for at in (0..bytes as u64).step_by(4) {
            let source = self.shown(from + at, false);
            let word = match self.reads {
                Reads::Memory => self.word(source),
                // SAFETY: the source, which is the test's own memory.
                Reads::Caches(lines) if lines[(at / 64 % 2) as usize] => unsafe {
                    (source as *const u32).read_volatile()
                },
                Reads::Caches(_) => self.word(source),
                Reads::Cut(bit) if source >> bit != 0 => 0x5555_0000 | at as u32,
                Reads::Cut(_) => self.word(source),
            };
            self.write_word(self.shown(to + at, true), word);
        }
    }

    fn ring_the_doorbell(&mut self, value: u32) {
        assert_eq!(value, if self.graphics { 1 } else { TOKEN });
        assert!(self.enabled, "the channel is not enabled");
        assert!(self.preempted.is_none(), "the channel was taken off");
        let stage = self.doorbells;
        self.doorbells += 1;
        let known = self.channel.unwrap();
        let put = self.word(known.user + 0x8c);
        let entries = if self.graphics { 512 } else { u32::MAX };
        let wanted = (stage as u32 + 1) % entries;
        assert_eq!(put, wanted, "one entry for each doorbell");
        // The host's part of the instance block.
        let block = |at: u64| self.word(known.instance + at);
        assert_eq!(block(0x10), 0xc76f, "the signature");
        assert_eq!(block(0xfc) >> 16 & 0xfff, 1, "the channel's number");
        assert_ne!(block(0xf4) & 0x1000, 0, "it writes its page back");
        assert_eq!(block(0xf4) & 0x100, 0, "a privileged channel");
        assert_eq!(self.long(known.instance + 0x220), 0x20_0000);
        self.find(Place::Buffer);
        let size = 1 << (block(0x4c) >> 16 & 0x1f);
        let ring = u64::from(block(0x48)) | u64::from(block(0x4c) & 0xff) << 32;
        while self.get != put {
            let entry = self.long(self.shown(ring + 8 * u64::from(self.get % size), false));
            let (start, words) = (entry & 0xff_ffff_fffc, (entry >> 42) as usize & 0x1f_ffff);
            self.do_commands(stage, start, words);
            self.get = (self.get + 1) % size;
        }
        self.write_word(known.user + 0x88, self.get);
        for (_, after, place, at, bits) in self.strays.clone().iter().filter(|s| s.0 == stage) {
            let address = self.find(*place).wrapping_add_signed(*at as isize as i64);
            self.later(*after, Work::Change(address, *bits));
        }
        for (_, after, register, bits) in self.events.clone().iter().filter(|e| e.0 == stage) {
            self.later(*after, Work::Raise(self.own(*register), *bits));
        }
        if self.context.is_some() && stage == 1 {
            self.later(100, Work::Raise(P + 0x148, 1 << 31));
        }
    }

    pub fn later(&mut self, after: After, work: Work) {
        if after < EVER / 2 {
            self.work.push((self.now + after, work));
        }
    }

    fn do_commands(&mut self, stage: usize, start: u64, words: usize) {
        let is_old = |(at, fault): &(usize, Fault)| {
            *at + 2 == stage && *fault == Fault::Stale(Part::Commands)
        };
        let is_old = self.kernels.faults.iter().any(is_old);
        let words: Vec<u32> = (0..words as u64)
            .map(|i| match self.shown(start + 4 * i, false) {
                at if is_old => self.word_before(at),
                at => self.word(at),
            })
            .collect();
        let mut words = words.into_iter();
        while let Some(header) = words.next() {
            assert_eq!(header >> 29, 1, "{header:#x}");
            let subchannel = header >> 13 & 7;
            for index in 0..header >> 16 & 0x1fff {
                let method = ((header & 0xfff) + index) * 4;
                let value = words.next().expect("cut off");
                self.methods.insert((subchannel, method), value);
                self.method(stage, subchannel, method, value);
            }
        }
    }

    fn method(&mut self, stage: usize, subchannel: u32, method: u32, value: u32) {
        if self.graphics {
            return self.graphics_method(stage, subchannel, method, value);
        }
        let get = |method: u32| self.methods.get(&(subchannel, method)).copied();
        let long = |high, low| u64::from(get(high).unwrap()) << 32 | u64::from(get(low).unwrap());
        let (mark_at, wrong) = self.marks[stage];
        match (subchannel, method) {
            (0, 0x6c) => {
                assert_eq!(get(0x68), Some(0));
                assert_eq!(value & 0xf, 1, "not a release");
                assert_eq!(value >> 20 & 1, stage as u32, "it must wait for the engine");
                let place = long(0x60, 0x5c);
                let number = get(0x64).unwrap() ^ wrong;
                let place = self.shown(place, true);
                self.later(mark_at, Work::Mark(place, number));
            }
            (4, 0) => assert_eq!(value, 0xc7b5),
            (4, 0x300) => {
                assert_eq!(get(0), Some(0xc7b5), "no class");
                assert_eq!(value & 0x3000, 0, "physical addresses");
                assert!(matches!(value, 0x185 | 0x18e), "{value:#x}");
                assert_eq!(get(0x41c), Some(1));
                let bytes = get(0x418).unwrap() as usize;
                assert_eq!(bytes, 0x1_0000);
                let (from, to) = (long(0x400, 0x404), long(0x408, 0x40c));
                assert_eq!((from, to), (0x45_0000, 0x49_0000));
                let (at, bytes) = self.copied;
                let mark = (value == 0x18e).then(|| {
                    (
                        self.shown(long(0x240, 0x244), true),
                        get(0x248).unwrap() ^ wrong,
                    )
                });
                self.later(at, Work::Copy(from, to, bytes));
                if let Some((place, number)) = mark {
                    self.later(mark_at, Work::Mark(place, number));
                }
            }
            (0, 0x5c..=0x68) | (4, 0x240..=0x248 | 0x400..=0x41c) => {}
            other => panic!("the method {other:x?}"),
        }
    }

    /// The first lines of step 7, all on subchannel 1.
    fn graphics_method(&mut self, stage: usize, subchannel: u32, method: u32, value: u32) {
        assert_eq!(subchannel, 1);
        if stage > 1 {
            return self.launch_method(stage, method, value);
        }
        let get = |method: u32| self.methods.get(&(1, method)).copied();
        let (mark_at, wrong) = self.marks[stage];
        let mark = match (stage, method) {
            (0, 0x6c) => {
                assert_eq!((get(0x68), value), (Some(0), 1));
                [0x60, 0x5c, 0x64]
            }
            (0, 0x5c..=0x68) => return,
            (1, 0) => {
                assert_eq!(value, 0xc7c0);
                // The copy of the image, and what must be another one in it.
                let image = |at: u64| self.word(self.shown(0x810_0000 + at, true));
                assert_eq!(image(0xfc), 0x600d_c0de, "no image");
                assert_eq!([image(0x10), image(0x14)], [34, 0x801_0000]);
                assert_eq!([image(0xa0), image(0xa4)], [2, 0x850_0000]);
                assert_eq!([image(0xf4), image(0xf8)], [0, 0]);
                if self.refuses_class {
                    self.marks[1].0 = EVER;
                    self.raised.insert(0x40_0100, 1 << 20);
                }
                return;
            }
            (1, 0x168) => {
                assert_eq!(get(0), Some(0xc7c0), "no class");
                assert_eq!(value, 8);
                assert_eq!(
                    [get(0x2a4), get(0x7b4)],
                    [Some(0xfe00_0000), Some(0xff00_0000)]
                );
                assert_eq!(
                    [get(0x21c), get(0x110), get(0x15c)],
                    [Some(0x1011), Some(0), Some(0)]
                );
                [0x164, 0x160, 0x158]
            }
            (1, 0x2a0 | 0x2a4 | 0x7b0 | 0x7b4 | 0x21c | 0x110 | 0x158..=0x164) => return,
            other => panic!("the method {other:x?}"),
        };
        let [high, low, number] = mark.map(|method| get(method).unwrap());
        let place = self.shown(u64::from(high) << 32 | u64::from(low), true);
        self.later(mark_at, Work::Mark(place, number ^ wrong));
    }

    /// Everything that this set of tables shows: the pages in memory.
    pub fn pages(&self, root: u64) -> Vec<u64> {
        let ranges = [(0x40_0000, 0x43_0000), (0x800_0000, 0x860_0000)];
        let places = ranges.into_iter().flat_map(|(a, b)| (a..b).step_by(4096));
        places
            .filter_map(|place| self.walk(root, place).map(|(memory, _)| memory))
            .collect()
    }

    // Registers.

    /// 0x600, whose other bits belong to `simulator.rs`.
    pub fn read_engines(&mut self, engines: u32) -> u32 {
        if let Some(value) = self.instead(0x600) {
            return value;
        }
        if self.engines_late > 0 && self.reset != Reset::Before {
            self.engines_late -= u32::from(self.engines_late != u32::MAX);
            return engines ^ OURS;
        }
        engines
    }

    pub fn write_engines(&mut self, engines: u32, value: u32) -> u32 {
        assert_ne!(value & 1 << 12, 0, "the graphics engine into reset");
        assert_eq!((engines ^ value) & !RESETS, 0, "another engine");
        self.refused |= self.refuse.contains(&0x600);
        self.engines_late = self.engines_late.max(1);
        match (self.reset, value & RESETS) {
            (Reset::Before, 0) => self.reset = Reset::In,
            (Reset::In, RESETS) if self.channel.is_none() => self.reset = Reset::Out,
            (Reset::Out, left) => {
                assert_eq!(left, RESETS & !OURS, "only ours, after a failure");
                self.reset = Reset::In;
            }
            other => panic!("0x600: {other:x?}"),
        }
        value ^ (engines ^ value) & self.engines_stuck
    }

    /// Our channel, wherever its table is.
    const fn place(&self, offset: u32) -> u32 {
        if offset == self.table + 4 {
            C
        } else {
            offset
        }
    }

    /// Whether an event of this PBDMA waits, or shows although it is gone.
    fn waits(&self, first: u32) -> bool {
        [first + 0x108, first + 0x148].iter().any(|event| {
            self.raised.get(event).is_some_and(|bits| *bits != 0)
                || self
                    .quiet
                    .get(event)
                    .is_some_and(|at| self.now - at < self.lag)
        })
    }

    /// A register, or `None` if it is none of these.
    pub fn read(&mut self, offset: u32, now: u64) -> Option<u32> {
        self.go_on(now);
        let raw = if self.graphics {
            offset
        } else {
            self.place(offset)
        };
        if let Some(value) = self.instead(raw) {
            return Some(value);
        }
        let offset = if self.graphics { self.own(raw) } else { raw };
        let known = matches!(
            offset,
            0x2_2444 | 0x10_0c80 | 0x10_0e4c..0x10_0e64 | 0x1710 | 0x1714
                | 0x4_0000..0x4_3000 | 0xc0_0000..0xd0_0000 | 0x10_4000..0x10_5000
        );
        if !known {
            return None;
        }
        let of_board: &[_] = if self.graphics { &GRAPHICS } else { &COPY };
        let of_board = of_board.iter().find(|(o, _)| *o == offset);
        let rest = |other: u32| of_board.map_or(other, |(_, value)| *value);
        let kept = |default: u32| self.kept.get(&offset).copied().unwrap_or(rest(default));
        let raised = self.raised.get(&offset).copied().unwrap_or(0);
        let gone = |i: usize| self.submits.is_empty() || self.left[i] || !self.enabled_once();
        let of_group = |i: usize| {
            if gone(i) {
                rest(0)
            } else {
                self.state << 13 | 0x1_0001
            }
        };
        let stays = self.stays(raw);
        let value = match offset {
            0x2_2444 => 4,
            0x10_0c80 => self.mmu[self.forgotten.len().min(2)],
            0x10_0e60 => raised,
            0x10_0e4c..0x10_0e60 => raised,
            0x1714 => self.bar2,
            0x1710 => {
                let busy = self.bar2_busy > 0;
                self.bar2_busy -= u32::from(busy && self.bar2_busy != u32::MAX);
                u32::from(busy) << 2 | 3
            }
            0x10_4000..0x10_5000 => {
                assert_eq!(self.reset, Reset::Out, "CHIP STOPS: {offset:#x} in reset");
                match offset {
                    0x10_4028 => 3,
                    // Four parts for nobody, then two for engines 2 and 3.
                    0x10_4100..0x10_4110 => 0xf,
                    0x10_4110 | 0x10_4114 => (offset - 0x10_4110) / 4 + 2,
                    _ if offset == CE + 0x14 => kept(0),
                    _ if offset == CE + 0x1c => {
                        let asked = kept(0);
                        asked | u32::from(asked & 0x100 != 0 && self.holds) << 9
                    }
                    _ if (CE..CE + 0x80).contains(&offset) => raised,
                    _ => panic!("{offset:#x} is not our copy engine"),
                }
            }
            C => {
                let on = u32::from(!gone(0)) << 6 | u32::from(!gone(1)) << 7;
                let still = self.cleared.is_some_and(|at| self.now - at < self.lag);
                u32::from(self.enabled) << 1 | on | raised | 0xc8 * u32::from(still)
            }
            _ if (L..L + 0x400).contains(&offset) => match offset - L {
                0x04 => rest(self.table | 0xb),
                0x80 => self.list[0],
                0x84 => self.list[1],
                0x8c => {
                    let since = self.now - self.submitted_at;
                    let pending = !self.submits.is_empty() && since < self.submitted;
                    u32::from(pending) << 15 | rest(0)
                }
                0x100 => {
                    let [first, second] = [P, P2].map(|of| u32::from(self.waits(of)));
                    raised | first << 16 | second << 17
                }
                0x200 => of_group(1) | raised,
                0x28 | 0x94 | 0x98 | 0x300 => kept(0),
                _ => rest(0) | raised,
            },
            _ if (P..P + 0x800).contains(&offset) => match offset - P {
                0x15c => of_group(0),
                0x14 => self.get,
                0xac => kept(0),
                0xc0 if self.context == Some(Context::NeedsMethods) => kept(0x8004_00c0),
                0xc8 | 0xd0 | 0xd8 if self.context == Some(Context::NeedsMethods) => {
                    kept(0x8004_0000 + offset)
                }
                0xc0 | 0xc8 | 0xd0 | 0xd8 if self.graphics => kept(0),
                _ => raised,
            },
            _ if (P2..P2 + 0x800).contains(&offset) => raised,
            // The graphics engine's table.
            0xc0_0004 => 0xc2_000b,
            _ => panic!("{offset:#x} is not of our runlist"),
        };
        Some(value ^ stays)
    }

    const fn enabled_once(&self) -> bool {
        self.enabled || self.preempted.is_some()
    }

    /// Returns whether this register is one of these.
    pub fn write(&mut self, offset: u32, value: u32, now: u64) -> bool {
        self.go_on(now);
        let raw = if self.graphics {
            offset
        } else {
            self.place(offset)
        };
        self.refused |= self.refuse.contains(&raw);
        self.written.push(raw);
        let offset = if self.graphics { self.own(raw) } else { raw };
        let is_context = |register: u32, bits: u32| register == P + 0x148 && bits >> 31 == 1;
        match offset {
            0x10_0cb8 => {
                assert_eq!(value & 0xf, 2, "not memory outside the CPU's caches");
                self.root = value;
            }
            0x10_0cbc => {
                assert_eq!(value, 0x8000_0001);
                self.forgotten.push(u64::from(self.root >> 4) << 12);
            }
            0x1714 => {
                assert_eq!(value >> 28, 0xb);
                assert_eq!(self.reset, Reset::Out);
                assert!(self.bar2 == 0, "BAR2 twice");
                self.bar2 = value;
                let root = self.find(Place::TablesOfBar2);
                assert!(self.forgotten.contains(&root), "old page tables of BAR2");
                self.find(Place::Buffer);
            }
            0x10_0e60 => {
                assert_eq!(value & !0x8000_00ff, 0, "{value:#x}");
                *self.raised.entry(offset).or_default() &= !value;
            }
            0x7_0010 => {
                self.flush_results();
                return false;
            }
            0xbb_0090 => self.ring_the_doorbell(value),
            C => self.write_channel(value),
            _ if offset == CE + 0x14 => {
                self.kept.insert(offset, value);
            }
            _ if offset == CE + 0x1c => {
                assert!(self.preempted.is_some(), "it holds only after a failure");
                self.kept.insert(offset, value);
            }
            _ if (L..L + 0x400).contains(&offset) => match offset - L {
                0x28 | 0x300 => {
                    self.kept.insert(offset, value);
                }
                0x94 => {
                    self.written_to_stop.push((offset, value));
                    self.kept.insert(offset, value);
                }
                0x80 | 0x84 => self.list[(offset - L - 0x80) as usize / 4] = value,
                0x88 => self.submit(value),
                0x98 => {
                    assert!(value == 0 || value == 0x100_0001);
                    assert!(!self.enabled, "the channel is still enabled");
                    self.preempted = Some(now);
                    if let Some((register, bits)) = self.at_preempt {
                        self.raise(register, bits);
                    }
                }
                0x100 => {
                    *self.raised.entry(offset).or_default() &= !value;
                }
                _ => panic!("{offset:#x} := {value:#x}"),
            },
            _ if (P..P + 0x800).contains(&offset) => match offset - P {
                0x108 | 0x148 => {
                    let comes_back = is_context(offset, value) && self.context.is_some();
                    if self.raised.get(&offset).is_some_and(|bits| *bits != 0) {
                        self.quiet.insert(offset, now);
                    }
                    *self.raised.entry(offset).or_default() &= !value;
                    if comes_back {
                        *self.raised.entry(offset).or_default() |= 1 << 31;
                    }
                }
                0xac => {
                    assert_eq!(value, 0x3_0000);
                    self.written_to_stop.push((offset, value));
                    self.kept.insert(offset, value);
                    if self.context == Some(Context::NeedsTarget) {
                        self.context = None;
                    }
                }
                0xc0 | 0xc8 | 0xd0 | 0xd8 => {
                    assert_eq!(value >> 31, 0, "a method of ours");
                    self.written_to_stop.push((offset, value));
                    self.kept.insert(offset, value);
                    if offset - P == 0xd8 && self.context == Some(Context::NeedsMethods) {
                        self.context = None;
                        // The others were thrown away before it.
                        assert_eq!(self.written_to_stop.len() % 4, 1);
                    }
                }
                _ => panic!("{offset:#x} := {value:#x}"),
            },
            0x4_0000..0x4_3000 | 0xc0_0000..0xd0_0000 | 0x10_4000..0x10_5000 => {
                panic!("{offset:#x} := {value:#x} is not ours")
            }
            _ => return false,
        }
        true
    }

    fn write_channel(&mut self, value: u32) {
        match value {
            2 => {
                assert_eq!(self.submits, [2], "enabled before the submit");
                assert!(self.now - self.submitted_at >= self.submitted);
                self.enabled = true;
            }
            3 => self.enabled = false,
            0x11 | 0x21 => {
                self.written_to_stop.push((C, value));
                *self.raised.entry(C).or_default() &= !(value & 0x30);
            }
            0xffff_ffff => {
                let is_off = self.submits.is_empty() || self.left == [true; 2];
                assert!(is_off && !self.enabled, "the channel is still in use");
                self.raised.remove(&C);
                self.cleared = Some(self.now);
            }
            _ => panic!("channel 1 := {value:#x}"),
        }
    }

    fn submit(&mut self, value: u32) {
        assert_eq!(self.reset, Reset::Out);
        self.submitted_at = self.now;
        self.submits.push(value);
        if value == 0 {
            assert_eq!(self.left, [true; 2], "an empty list too early");
            return;
        }
        assert_eq!((value, self.submits.len()), (2, 1), "a second submit");
        assert_ne!(self.bar2, 0, "without BAR2");
        assert!(!self.raised.contains_key(&(P + 0x108)) || self.raised[&(P + 0x108)] == 0);
        assert_eq!(self.list[0] & 0xfff, 3);
        let runlist = u64::from(self.list[1]) << 32 | u64::from(self.list[0] & !0xfff);
        let word = |i: u64| self.word(runlist + 4 * i);
        // One group with one channel, both number 1.
        assert_eq!([word(0), word(1), word(2)], [0x8003_0001, 1, 1]);
        assert_eq!((word(4) & 0x1ff, word(6) & 0xfff), (0xf0, 1));
        let known = Known {
            user: u64::from(word(5)) << 32 | u64::from(word(4) & !0x1ff),
            instance: u64::from(word(7)) << 32 | u64::from(word(6) & !0xfff),
            runlist,
        };
        assert!(
            self.forgotten.contains(&self.root_of(known)),
            "the GPU may still know old page tables"
        );
        // The page that both write is empty at first.
        assert!((0..128).all(|i| self.word(known.user + i * 4) == 0));
        if self.graphics {
            assert!(self.is_saved, "a channel before its image was saved");
        }
        self.channel = Some(known);
        if self.graphics {
            self.open_for_launches(self.root_of(known));
        }
    }
}
