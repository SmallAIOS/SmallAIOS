// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The PMU, FECS and GPCCS of the pretend Orin, with pretend programs: part of
//! `simulator.rs`, and like that one written from the documents and not with
//! the driver's constants.
//!
//! The PMU's program closes the PMU while it starts and while it works on a
//! command: an access then gets an error answer and leaves an error flag. It
//! goes on only when its log is read, and what it writes to memory is seen
//! only after the CPU has forgotten its own copy. It panics at a second start,
//! at a command that it does not know, and at an access without a look at its
//! state just before.

use alloc::{vec, vec::Vec};

use super::acr_simulator::Ranges;

/// Microseconds since the PMU's start.
type After = u64;
pub const EVER: u64 = u64::MAX;

/// What the program does with a command.
#[derive(Debug, Clone)]
pub struct Reply {
    /// It closes the PMU so long after the command came, and opens it then.
    pub closed: (u64, u64),
    /// When it has taken the command.
    pub taken: u64,
    pub result: u8,
    /// The first bytes of its messages, and when they come.
    pub messages: Vec<[u8; 4]>,
    pub answered: u64,
    /// What it writes over the kind of command.
    pub kind: Option<[u8; 2]>,
}

impl Reply {
    fn good(number: u8) -> Self {
        Self {
            closed: (100, 1500),
            taken: 1500,
            result: 0,
            // Size, flags and number of an answer.
            messages: vec![[0x0a, 44, 0, number]],
            answered: 6500,
            kind: None,
        }
    }
}

pub struct Pmu {
    /// Its registers before the start, where they are not zero.
    pub at_rest: Vec<(u32, u32)>,
    pub boot: (After, u32),
    pub opens: After,
    /// So often its state gives an error answer.
    pub silent: u32,
    /// The log ring: how it is told of, and the text with its place.
    pub about: [u32; 4],
    pub log: Vec<(After, Vec<u8>)>,
    /// Where the log begins.
    pub log_from: u32,
    /// The first message, sent once so many bytes of the log were read.
    pub init: [u8; 64],
    pub init_at: After,
    pub init_slot: u32,
    pub log_wanted: usize,
    pub replies: [Reply; 2],
    /// More times in which it is closed.
    pub closed: Vec<(After, After)>,
    /// Registers that read so from some time on.
    pub later: Vec<(After, u32, u32)>,
    /// From then on these error flags are set, once.
    pub flags_later: Option<(After, [u32; 3])>,
    /// Writes to these registers are lost, so often.
    pub lost: Vec<(u32, u32)>,
    /// What the programs change in memory, as offsets into the region.
    pub writes: Vec<u64>,
    /// FECS: when it says what after its start, and in its error word.
    pub fecs: Vec<(u64, u32)>,
    pub fecs_error: u32,
    /// TPCs of each PES.
    pub masks: [u32; 2],
    /// A late answer to the first method, and the answer to the second.
    pub late: Option<(u64, u32)>,
    pub size: (u64, u32),

    /// The same later than the start, and events that it sends.
    pub late_writes: Vec<(After, u64)>,
    pub late_messages: Vec<(After, [u8; 4])>,

    /// These reads of registers of the PMU's, counted from the end of step 4
    /// on, find it closed.
    pub refuse_reads: Vec<usize>,
    /// From then on all of them give only error answers.
    pub silent_from: After,
    reads: usize,

    pub starts: u32,
    pub commands: Vec<Vec<u8>>,
    pub acknowledged: Vec<u32>,
    now: u64,
    started: Option<u64>,
    looked: Option<u64>,
    told: [u32; 2],
    forgotten: bool,
    root: u32,
    /// Settings that were written, or were there before.
    pub kept: Vec<(u32, u32)>,
    /// The data memory. The end of it tells of the log.
    pub data: Vec<u8>,
    place: u32,
    logged: usize,
    written: u32,
    read: u32,
    heads: [u32; 2],
    tails: [u32; 2],
    init_sent: bool,
    sent: Option<(u64, u32)>,
    done: usize,
    loaded: bool,
    gpccs_started: bool,
    fecs_started: Option<u64>,
    ready: u32,
    error: u32,
    methods: Vec<(u64, u32, u32)>,
    method_data: u32,
    /// Written to memory, and not seen by the CPU yet.
    unseen: Vec<(u64, Vec<u8>)>,
    refused: bool,
}

/// The longest time between the look at the state and an access.
const JUST_NOW: u64 = 5000;
const DATA_BYTES: usize = 0x1_0000;

pub fn init_message() -> [u8; 64] {
    let mut init = [0; 64];
    init[4] = 1;
    // More than fits.
    init[5] = 64;
    init[22] = 1;
    init[38..40].copy_from_slice(&2048u16.to_le_bytes());
    init
}

impl Pmu {
    pub fn new() -> Self {
        let line = |n: usize, length: usize| {
            let mut line = vec![b'a' + n as u8; length];
            line.push(0);
            (30_000 + n as u64 * 10, line)
        };
        Self {
            at_rest: vec![(0x10_a0f4, 0x1_a733), (0x10_b388, 0x10)],
            boot: (20_000, 3),
            opens: 30_000,
            silent: 2,
            about: [0, 0, 0x3f0, 0xf007_ba11],
            log: vec![
                line(0, 60),
                line(1, 40),
                line(2, 70),
                line(3, 50),
                line(4, 46),
            ],
            log_from: 0,
            init: init_message(),
            init_at: 31_000,
            init_slot: 0,
            log_wanted: 271,
            replies: [Reply::good(1), Reply::good(2)],
            closed: Vec::new(),
            later: Vec::new(),
            flags_later: None,
            lost: Vec::new(),
            writes: Vec::new(),
            fecs: vec![(2000, 1)],
            fecs_error: 0,
            masks: [3, 0xc],
            late: None,
            size: (3000, 0x7_d500),
            late_writes: Vec::new(),
            late_messages: Vec::new(),
            refuse_reads: Vec::new(),
            silent_from: EVER,
            reads: 0,
            starts: 0,
            commands: Vec::new(),
            acknowledged: Vec::new(),
            now: 0,
            started: None,
            looked: None,
            told: [0; 2],
            forgotten: false,
            root: 0,
            kept: Vec::new(),
            data: vec![0; DATA_BYTES],
            place: 0,
            logged: 0,
            written: 0,
            read: 0,
            heads: [0; 2],
            tails: [0; 2],
            init_sent: false,
            sent: None,
            done: 0,
            loaded: false,
            gpccs_started: false,
            fecs_started: None,
            ready: 0,
            error: 0,
            methods: Vec::new(),
            method_data: 0,
            unseen: Vec::new(),
            refused: false,
        }
    }

    /// Microseconds since the start.
    pub fn age(&self) -> u64 {
        self.started.map_or(0, |start| self.now - start)
    }

    /// Whether the last access was refused.
    pub fn was_refused(&mut self) -> bool {
        core::mem::take(&mut self.refused)
    }

    fn is_closed(&self) -> bool {
        let age = self.age();
        let busy = self.sent.is_some_and(|(at, _)| {
            let (from, to) = self.replies[self.done.min(1)].closed;
            (at.saturating_add(from)..at.saturating_add(to)).contains(&age)
        });
        let closed = self.closed.iter().any(|(a, b)| (*a..*b).contains(&age));
        age < self.opens || busy || closed
    }

    /// The program goes on up to this time.
    pub fn go_on(&mut self, now: u64) {
        self.now = now;
        let Some(start) = self.started else { return };
        let age = now - start;
        let ring = self.about[2].max(1);
        while let Some((_, text)) = self.log.get(self.logged).filter(|(at, _)| *at <= age) {
            // It waits when the ring is full.
            let free = (self.read + ring - self.written - 1) % ring;
            if text.len() > free as usize {
                break;
            }
            for byte in text {
                let at = self.data.len() - 16 - ring as usize + self.written as usize;
                self.data[at] = *byte;
                self.written = (self.written + 1) % ring;
            }
            self.logged += 1;
        }
        let taken = (self.read + ring - self.log_from) % ring;
        if !self.init_sent && self.init_at <= age && taken as usize >= self.log_wanted {
            self.init_sent = true;
            self.message(self.init);
        }
        let is_due = |(at, _): &mut (After, [u8; 4])| *at <= age;
        let due: Vec<_> = self.late_messages.extract_if(.., is_due).collect();
        for (_, bytes) in due {
            let mut message = [0; 64];
            message[4..8].copy_from_slice(&bytes);
            self.message(message);
        }
        let Some((at, slot)) = self.sent else { return };
        let reply = self.replies[self.done.min(1)].clone();
        if age >= at.saturating_add(reply.taken) {
            self.tails[0] = (slot + 1) % 16;
        }
        if age >= at.saturating_add(reply.answered) {
            let command = self.commands.last().unwrap();
            let kind = reply.kind.unwrap_or([command[20], command[21]]);
            // The result, and the time it took.
            let mut answer = vec![kind[0], kind[1], 0, reply.result, 0, 0, 0, 0];
            answer.extend([1, 2, 3, 4]);
            let place = self.surface() + 0x8200 + 2048 * u64::from(slot) + 20;
            self.unseen.push((place, answer));
            for bytes in &reply.messages {
                let mut message = [0; 64];
                message[4..8].copy_from_slice(bytes);
                self.message(message);
            }
            self.loaded |= self.done == 1;
            self.sent = None;
            self.done += 1;
        }
    }

    /// What a program has written to memory since the last time.
    pub fn late_strays(&mut self) -> Vec<u64> {
        let age = self.age();
        let due = self.late_writes.extract_if(.., |(at, _)| *at <= age);
        due.map(|(_, place)| place).collect()
    }

    fn message(&mut self, bytes: [u8; 64]) {
        let place = self.surface() + 0x1_0200 + 64 * u64::from(self.heads[1]);
        self.unseen.push((place, bytes.to_vec()));
        self.heads[1] = (self.heads[1] + 1) % 16;
    }

    fn told_at(&self) -> u64 {
        let [low, high] = self.told;
        (u64::from(high) << 32 | u64::from(low)) - (0x8060_0000 << 32)
    }

    /// Where the surface is: from the page tables, as the program finds it.
    fn surface(&self) -> u64 {
        // The last of five tables is the last page of them.
        let last = (u64::from(self.root >> 4) << 12) + 4 * 4096;
        u64::from(memory(last, 0)) >> 8 << 12
    }

    /// The CPU has forgotten what it knew of this memory. Returns whether the
    /// PMU had written there.
    pub fn seen(&mut self, start: u64, length: u64) -> bool {
        let mut any = false;
        let inside = |place: &u64| (start..start + length).contains(place);
        for (place, bytes) in self.unseen.extract_if(.., |(place, _)| inside(place)) {
            any = true;
            for (at, byte) in (place..).zip(bytes) {
                // SAFETY: in the memory of the test's region, as `start`
                // checked before anything was written.
                unsafe { (at as *mut u8).write_volatile(byte) };
            }
        }
        any
    }

    /// A register, or `None` if it is none of these.
    pub fn read(&mut self, offset: u32) -> Option<u32> {
        let age = self.age();
        if let 0x40_9100..0x40_9c1c | 0x41_a100..0x41_a180 | 0x50_2800..0x50_28d8 | 0x40_0100 =
            offset
        {
            return self.read_cores(offset);
        }
        let kept = self.kept.iter().rev().find(|(o, _)| *o == offset);
        match offset {
            0x17_e2b4 => return Some(kept.map_or(0x10_0000, |(_, v)| *v)),
            // Room for requests, and all done.
            0x10_0c80 => return Some(kept.map_or(0x0800_0000, |(_, v)| *v) | 0x10_8000),
            0x10_0800 => return Some(kept.map_or(2, |(_, v)| *v)),
            0x4c20 => return Some(kept.map_or(4, |(_, v)| *v)),
            0x4c7c => return Some(2),
            0x50_0c30 => return Some(self.masks[0]),
            0x50_0c34 => return Some(self.masks[1]),
            0x50_0c50 => return Some(3),
            0x50_01d0 | 0x50_0c10..0x50_0c20 | 0x50_4608 | 0x50_4e08 | 0x50_5608 | 0x50_5e08 => {
                return Some(kept.map_or(0, |(_, v)| *v));
            }
            _ => {}
        }
        if !matches!(offset, 0x10_a000..0x10_c000) {
            return None;
        }
        self.reads += 1;
        let silent = self.refuse_reads.contains(&(self.reads - 1)) || age >= self.silent_from;
        if self.started.is_some() && silent {
            self.refused = true;
            return Some(0xbadf_5620);
        }
        let mailbox = |i: usize| Some(self.told[i]);
        if self.started.is_none() {
            let rest = self.at_rest.iter().find(|(o, _)| *o == offset);
            return match (rest, offset) {
                (Some((_, value)), _) => Some(*value),
                (_, 0x10_a040) => mailbox(0),
                (_, 0x10_a044) => mailbox(1),
                _ => Some(0),
            };
        }
        if offset == 0x10_b65c {
            let (at, result) = self.boot;
            return Some(if age >= at { result } else { 0 });
        }
        if offset == 0x10_a0f4 {
            if self.silent > 0 {
                self.silent -= 1;
                self.refused = true;
                return Some(0xbadf_5620);
            }
            self.looked = (!self.is_closed()).then_some(self.now);
            return Some(0x1_8733 | u32::from(self.is_closed()) << 13);
        }
        assert!(
            self.looked.is_some_and(|at| self.now - at <= JUST_NOW),
            "{offset:#x} without a look at the PMU's state"
        );
        if self.is_closed() {
            self.refused = true;
            return Some(0xbadf_5620);
        }
        let later = self.later.iter().rev();
        if let Some((.., value)) = later.clone().find(|(at, o, _)| *at <= age && *o == offset) {
            return Some(*value);
        }
        Some(match offset {
            0x10_a040 => self.told[0],
            0x10_a044 => self.told[1],
            0x10_a108 => (self.data.len() as u32 / 256) << 9 | 256,
            0x10_a1c4 => {
                let at = self.place as usize;
                self.place += 4;
                let about = self.data.len() - 16;
                match at.checked_sub(about) {
                    Some(at) => self.about[at / 4],
                    None => u32::from_le_bytes(self.data[at..][..4].try_into().unwrap()),
                }
            }
            0x10_a81c => self.written,
            0x10_a83c => self.read,
            0x10_a804 => self.heads[0],
            0x10_a824 => self.tails[0],
            0x10_a4c8 => self.heads[1],
            0x10_a4cc => self.tails[1],
            // The log and the messages, and what goes to the CPU.
            0x10_a008 => 0xc0,
            0x10_b528 => 0xd0,
            0x10_b52c => 0x0140_00d0,
            _ => 0,
        })
    }

    fn read_cores(&mut self, offset: u32) -> Option<u32> {
        let since = |at: u64| self.now - at;
        let age = self.age();
        let mut later = self.later.iter().rev();
        if let Some((.., value)) = later.find(|(at, o, _)| *at <= age && *o == offset) {
            return Some(*value);
        }
        Some(match offset {
            0x40_9800 => {
                let mut ready = self.ready;
                for (at, method, data) in &self.methods {
                    let answer = match (method, data) {
                        (0x21, 0x3fff_ffff) => self.late,
                        (0x10, 0) => Some(self.size),
                        other => panic!("FECS does not know the method {other:?}"),
                    };
                    if let Some((_, value)) = answer.filter(|(wait, _)| since(*at) >= *wait) {
                        ready = value;
                    }
                }
                if let (Some(start), []) = (self.fecs_started, &self.methods[..]) {
                    let said = self.fecs.iter().rev();
                    if let Some((_, value)) = said.clone().find(|(at, _)| since(start) >= *at) {
                        ready = *value;
                    }
                }
                ready
            }
            0x40_9818 if self.fecs_started.is_some() => self.fecs_error,
            0x40_9818 => self.error,
            0x40_9280 if self.loaded => 0xaf88,
            _ => 0,
        })
    }

    /// Returns whether this register is one of these.
    pub fn write(&mut self, (offset, value): (u32, u32), cleaned: &Ranges) -> bool {
        let lost = self
            .lost
            .iter_mut()
            .find(|(o, left)| *o == offset && *left > 0);
        if let Some((_, left)) = lost {
            *left -= 1;
            return true;
        }
        let in_pmu = matches!(offset, 0x10_a000..0x10_c000);
        if in_pmu && self.started.is_some() {
            assert!(
                self.looked.is_some_and(|at| self.now - at <= JUST_NOW),
                "write {offset:#x} without a look at the PMU's state"
            );
            if self.is_closed() {
                self.refused = true;
                return true;
            }
        }
        let started = self.started.is_some();
        match (offset, value) {
            (0x17_e2b4 | 0x10_0c80 | 0x10_0800 | 0x4c20, _) => {
                assert!(!started, "{offset:#x} after the start");
                self.kept.push((offset, value));
            }
            (0x50_01d0, 3)
            | (0x50_0c10..0x50_0c20 | 0x50_4608 | 0x50_4e08 | 0x50_5608 | 0x50_5e08, 0..4) => {
                assert!(
                    self.init_sent && self.commands.is_empty(),
                    "{offset:#x} now"
                );
                self.kept.push((offset, value));
            }
            (0x10_0cb8, _) => {
                assert_eq!(value & 0xf, 2, "not memory outside the CPU's caches");
                self.root = value;
            }
            (0x10_0cbc, 0x8000_0001) => {
                assert_ne!(self.root, 0);
                self.forgotten = true;
            }
            (0x10_a040, _) if !started => self.told[0] = value,
            (0x10_a044, _) if !started => self.told[1] = value,
            (0x10_b388, 1) => self.start(cleaned),
            (0x10_a004, _) => assert_eq!(value & !0xd0, 0),
            (0x10_a1c0, 0x200_0000..0x201_0000) => self.place = value & 0xffff,
            (0x10_a83c, _) => {
                assert!(value < self.about[2]);
                self.acknowledged.push(value);
                self.read = value;
            }
            (0x10_a4cc, _) => {
                assert_eq!(value, (self.tails[1] + 1) % 16, "a message was left out");
                assert_ne!(self.tails[1], self.heads[1], "there is no message");
                self.tails[1] = value;
            }
            (0x10_a804, _) => self.command(value, cleaned),
            (0x41_a130, 2) => {
                assert!(self.loaded, "GPCCS is not loaded");
                self.gpccs_started = true;
            }
            (0x40_9804, 1) | (0x40_9b00, 0) => {}
            (0x40_9800, 0) => {
                self.methods.clear();
                self.ready = 0;
                // Later it says only what it is asked.
                self.fecs.retain(|_| self.fecs_started.is_none());
            }
            (0x40_9818, 0) => self.error = 0,
            (0x40_9130, 2) => {
                assert!(self.gpccs_started, "GPCCS comes first");
                assert!(self.fecs_started.is_none(), "FECS is started twice");
                self.fecs_started = Some(self.now);
            }
            (0x40_9500, _) => self.method_data = value,
            (0x40_9504, _) => {
                let method = (self.now, value, self.method_data);
                self.methods.push(method);
            }
            _ => return false,
        }
        true
    }

    /// The boot ROM and the program look at what they were given.
    fn start(&mut self, cleaned: &Ranges) {
        assert_eq!(self.starts, 0, "the PMU is started twice");
        self.starts = 1;
        assert!(self.forgotten, "the GPU may still know old page tables");
        let is_clean = |address: u64, length: u64| {
            let inside = |(s, l): &(u64, u64)| *s <= address && address + length <= s + l;
            assert!(cleaned.iter().any(inside), "{address:#x} was not cleaned");
        };
        let told = self.told_at();
        is_clean(told, 4096);
        assert_eq!(memory(told, 0).to_le_bytes(), *b"MRVN");
        assert_eq!(memory(told, 4), 0x1_00b8);
        // The instance block leads to the tables that the GPU has forgotten,
        // and those to the surface.
        let block = u64::from(memory(told, 0xb4) & 0x0fff_ffff) << 12;
        is_clean(block, 4096);
        let root = u64::from(self.root >> 4) << 12;
        is_clean(root, 5 * 4096);
        let [low, high] = [0x200, 0x204].map(|at| u64::from(memory(block, at)));
        assert_eq!(high << 32 | low, root | 0xc07);
        is_clean(self.surface(), 1 << 20);
        self.started = Some(self.now);
        (self.written, self.read) = (self.log_from, self.log_from);
        self.heads[1] = self.init_slot;
        self.tails[1] = self.init_slot;
    }

    fn command(&mut self, head: u32, cleaned: &Ranges) {
        let slot = self.heads[0];
        assert!(self.init_sent && self.sent.is_none(), "a command too early");
        assert_eq!(head, (slot + 1) % 16);
        let place = self.surface() + 0x8200 + 2048 * u64::from(slot);
        assert!(cleaned.contains(&(place / 64 * 64, 2048)), "not cleaned");
        let words = (0..512).flat_map(|i| memory(place, i * 4).to_le_bytes());
        let command: Vec<u8> = words.collect();
        self.heads[0] = head;
        self.commands.push(command);
        self.sent = Some((self.age(), slot));
    }
}

fn memory(address: u64, at: usize) -> u32 {
    // SAFETY: only for addresses that the driver took from the test's region:
    // each was cleaned, which only memory of a region is.
    unsafe { ((address + at as u64) as *const u32).read_volatile() }
}
