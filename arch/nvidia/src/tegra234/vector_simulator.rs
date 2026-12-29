// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The launches of step 8 on the pretend Orin: part of `copy_simulator.rs`,
//! which has the channel, and like that one written from the documents and not
//! with the driver's constants.
//!
//! It decodes descriptor and bank itself, reads what the kernel reads out of
//! the GPU's view of memory, and works out the results. They get to memory only
//! as on the chip: written back by the commands, then flushed by the CPU. The
//! descriptor is written back, too, in a word that belongs to the hardware.
//!
//! It panics at whatever a driver must never do: a launch before the second
//! mark, a doorbell while a launch runs, a descriptor where the GPU may not
//! write, a change of a bank, a descriptor or commands that were used, commands
//! in another order.

use alloc::{collections::BTreeMap, vec::Vec};

use super::copy_simulator::{Copy, Work, EVER};

/// What goes wrong with one launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// It leaves its mark and writes no result.
    Nothing,
    /// These bits of one result are wrong.
    Number(usize, u32),
    /// The results of the launch before, by its bank.
    Old,
    /// The results come so many microseconds after the mark.
    Late(u64),
    /// The mark comes at once, and the results when the kernel ends.
    Early,
    /// Only this one does.
    LateNumber(usize, u64),
    /// This one is written once more after the mark, with other bits.
    Again(usize, u64),
    /// The mark comes after so many microseconds, or with other bits.
    Mark(u64, u32),
    NeverEnds,
    /// It also changes these bits of a byte, where the channel sees it.
    Stray(u64, u8),
    /// The same in memory that the CPU knows by its address.
    StrayInMemory(u64, u8),
    /// It leaves these bits in a register, and ends or not.
    Error(u32, u32, bool),
    /// These bits of a word of its own descriptor.
    Descriptor(u64, u32),
    /// The time in its report is 0.
    NoClock,
}

/// Which kernel this code is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    Add,
    Last,
}

pub struct Kernels {
    /// The code of the kernels that it knows.
    pub programs: Vec<(Vec<u8>, Program)>,
    /// How long `vector_add` takes, and 1000 rounds of `write_last`.
    pub add_takes: u64,
    pub rounds_take: u64,
    /// By the launch, counted from 0.
    pub faults: Vec<(usize, Fault)>,
    /// Registers that give only error answers from the first launch on.
    pub silent: Vec<u32>,
    /// The hardware's word in each descriptor.
    pub writes_descriptors: bool,
    /// What each launch did: program, inputs and output, and its number.
    pub launches: Vec<(Program, Vec<u64>, u32)>,

    /// When the last one ends.
    ends: u64,
    /// The mark of the last one was written.
    marked: bool,
    expected: usize,
    descriptor: u64,
    /// Results in the GPU's caches, from when on, and in memory after a flush.
    held: Vec<(u64, u64, u32)>,
    written_back: bool,
    before: Vec<u32>,
    /// Pages of the channel that the CPU may still write to, by address.
    open: BTreeMap<u64, u64>,
}

impl Kernels {
    pub fn new() -> Self {
        Self {
            programs: Vec::new(),
            add_takes: 30,
            rounds_take: 200,
            faults: Vec::new(),
            silent: Vec::new(),
            writes_descriptors: false,
            launches: Vec::new(),
            ends: 0,
            marked: true,
            expected: 0,
            descriptor: 0,
            held: Vec::new(),
            written_back: false,
            before: Vec::new(),
            open: BTreeMap::new(),
        }
    }

    pub fn is_marked(&mut self) {
        self.marked = true;
    }
}

/// The commands of a launch in their order: method and value. None: any.
const COMMANDS: [(u32, Option<u32>); 9] = [
    (0x2b4, None),
    (0x2c0, Some(3)),
    (0x110, Some(0)),
    (0x21c, Some(0x14)),
    (0x158, None),
    (0x15c, Some(0)),
    (0x160, None),
    (0x164, Some(0)),
    (0x168, Some(0)),
];
const THREADS: usize = 1024;

/// i steps of x -> x * 0x9e3779b1 + 1, by the highest bit first.
fn after_rounds(x: u32, rounds: u32) -> u32 {
    let (mut factor, mut sum) = (1u32, 0u32);
    for bit in (0..32).rev() {
        // Twice as many: M^2n and (1 + M^n) times the sum.
        sum = sum.wrapping_mul(factor.wrapping_add(1));
        factor = factor.wrapping_mul(factor);
        if rounds >> bit & 1 == 1 {
            sum = sum.wrapping_mul(0x9e37_79b1).wrapping_add(1);
            factor = factor.wrapping_mul(0x9e37_79b1);
        }
    }
    x.wrapping_mul(factor).wrapping_add(sum)
}

impl Copy {
    /// What the channel shows in this page, for [`Copy::may_change_for_a_launch`].
    pub fn open_for_launches(&mut self, root: u64) {
        let ranges = [
            (0x40_0000, 0x43_0000),
            (0x1001_0000, 0x1003_0000),
            (0x1003_1000, 0x1004_1000),
            (0x1009_0000, 0x100d_0000),
        ];
        for place in ranges.into_iter().flat_map(|(a, b)| (a..b).step_by(4096)) {
            if let Some((memory, _)) = self.walk(root, place) {
                self.kernels.open.insert(memory, place);
            }
        }
    }

    pub fn kernel_runs(&self) -> bool {
        self.now < self.kernels.ends
    }

    /// Between two launches the CPU may write results, and what belongs to the
    /// next launch.
    pub fn may_change_for_a_launch(&self, line: u64, new: &[u8; 64]) -> bool {
        let kernels = &self.kernels;
        let Some(place) = kernels.open.get(&(line / 4096 * 4096)) else {
            return false;
        };
        if self.doorbells < 2 || self.kernel_runs() || !kernels.marked {
            return false;
        }
        let place = place + line % 4096;
        let next = self.doorbells as u64 - 2;
        let inside = |start: u64, bytes: u64| {
            let start = start + next * bytes;
            (start..start + bytes).contains(&place)
        };
        if (0x40_0000..0x40_1000).contains(&place) {
            let old = self.memory_line(line);
            let own = 0x40_0010 + next * 8;
            return (0..64)
                .filter(|at| new[*at as usize] != old[*at as usize])
                .all(|at| (own..own + 8).contains(&(place + at)));
        }
        place >= 0x1009_0000
            || inside(0x1001_0000, 512)
            || inside(0x1003_1000, 256)
            || inside(0x41_0400, 128)
    }

    fn words_at(&self, place: u64, count: usize, write: bool) -> Vec<(u64, u32)> {
        let mut page = (EVER, 0);
        let words = (place..).step_by(4).take(count);
        let one = |place: u64| {
            if page.0 != place / 4096 {
                page = (place / 4096, self.shown(place / 4096 * 4096, write));
            }
            let at = page.1 + place % 4096;
            (at, self.word(at))
        };
        words.map(one).collect()
    }

    /// One method of a launch, which is doorbell `stage`.
    pub fn launch_method(&mut self, stage: usize, method: u32, value: u32) {
        let (wanted, fixed) = COMMANDS[self.kernels.expected];
        assert_eq!(method, wanted, "the commands of a launch in another order");
        assert!(
            fixed.is_none_or(|fixed| fixed == value),
            "{method:#x} := {value:#x}"
        );
        let first = self.kernels.expected == 0;
        self.kernels.expected = (self.kernels.expected + 1) % COMMANDS.len();
        let launch = stage - 2;
        let own = |method| self.method_value(method);
        let fault = self.kernels.faults.iter().find(|(at, _)| *at == launch);
        let fault = fault.map(|(_, fault)| *fault);
        match method {
            0x2b4 => {
                assert!(first && !self.kernel_runs(), "a launch while one runs");
                assert!(self.kernels.marked, "a launch before the last mark");
                assert_eq!(own(0), Some(0xc7c0), "no compute class");
                self.kernels.descriptor = u64::from(value) << 8;
            }
            0x2c0 => self.start(launch, fault),
            0x21c => self.kernels.written_back = true,
            0x168 => {
                assert!(self.kernels.written_back, "the results stay in the shader");
                let place = u64::from(own(0x160).unwrap());
                assert_eq!(place, 0x42_0080 + launch as u64 * 64);
                let place = self.shown(place, true);
                let number = own(0x158).unwrap();
                let (after, wrong) = match fault {
                    Some(Fault::Mark(after, wrong)) => (after, wrong),
                    Some(Fault::NeverEnds | Fault::Error(_, _, false)) => (EVER, 0),
                    _ => (0, 0),
                };
                self.kernels.marked = false;
                let ends = match fault {
                    Some(Fault::Early) => 0,
                    _ => self.kernels.ends.saturating_sub(self.now),
                };
                let after = ends.saturating_add(after).saturating_add(5);
                let is_silent = fault == Some(Fault::NoClock);
                self.later(after, Work::Report(place, number ^ wrong, is_silent));
            }
            _ => {}
        }
    }

    /// Decode the descriptor, and do what the kernel does.
    fn start(&mut self, launch: usize, fault: Option<Fault>) {
        let place = self.kernels.descriptor;
        assert_eq!(place, 0x1003_1000 + launch as u64 * 256);
        let descriptor = self.words_at(place, 64, true);
        let bits = |first: u32, last: u32| {
            (first..=last).rev().fold(0u64, |value, bit| {
                let word = descriptor[bit as usize / 32].1;
                value << 1 | u64::from(word >> (bit % 32) & 1)
            })
        };
        assert_eq!([bits(576, 579), bits(580, 583)], [0, 3], "its version");
        let blocks = [bits(384, 415), bits(416, 431), bits(448, 463)];
        let threads = [bits(592, 607), bits(608, 623), bits(624, 639)];
        assert_eq!((blocks, threads), ([4, 1, 1], [256, 1, 1]));
        assert_eq!(bits(640, 647), 1, "its banks");
        let (code, bank) = (bits(1536, 1584), bits(1024, 1072));
        let bank_bytes = bits(1075, 1087) * 16;
        let known = self.kernels.programs.iter().find(|(bytes, _)| {
            let found = self.words_at(code, bytes.len() / 4, false);
            let found = found.iter().flat_map(|(_, word)| word.to_le_bytes());
            found.eq(bytes.iter().copied())
        });
        let program = known.expect("code that is no kernel").1;
        let bank: Vec<u32> = {
            let words = self.words_at(bank, 128, false);
            words.into_iter().map(|(_, word)| word).collect()
        };
        assert_eq!([bank[0], bank[3]], [256, 4], "the bank's own words");
        let word = |at: usize| {
            assert!((at as u64) < bank_bytes);
            bank[at / 4]
        };
        let address = |at: usize| u64::from(word(at)) | u64::from(word(at + 4)) << 32;
        let (output, results, takes, addresses, number) = match program {
            Program::Add => {
                let [a, b, c] = [0x160, 0x168, 0x170].map(address);
                let count = word(0x178);
                assert_eq!(count as usize, THREADS);
                let [first, second] = [a, b].map(|place| self.words_at(place, THREADS, false));
                let sums = first.iter().zip(&second).map(|((_, a), (_, b))| {
                    let sum = f32::from_bits(*a) + f32::from_bits(*b);
                    assert!(sum.is_normal());
                    sum.to_bits()
                });
                let sums: Vec<u32> = sums.collect();
                (c, sums, self.kernels.add_takes, [a, b, c].to_vec(), count)
            }
            Program::Last => {
                let (out, rounds) = (address(0x160), word(0x168));
                let all = (0..THREADS as u32).map(|i| after_rounds(i, rounds));
                let takes = u64::from(rounds) * self.kernels.rounds_take / 1000;
                (out, all.collect(), takes, [out].to_vec(), rounds)
            }
        };
        self.kernels.launches.push((program, addresses, number));
        let places = self.words_at(output, THREADS, true);
        let ends = match fault {
            Some(Fault::NeverEnds | Fault::Error(_, _, false)) => EVER,
            _ => self.now + takes,
        };
        self.kernels.ends = ends;
        self.kernels.written_back = false;
        assert!(self.kernels.held.is_empty(), "results that nobody flushed");
        let after = ends.saturating_sub(self.now);
        for (at, ((place, _), result)) in places.iter().zip(&results).enumerate() {
            let held = match fault {
                Some(Fault::Nothing | Fault::NeverEnds | Fault::Error(..)) => continue,
                Some(Fault::Number(wrong, bits)) if wrong == at => *result ^ bits,
                Some(Fault::Old) => self.kernels.before[at],
                Some(Fault::Late(late)) => {
                    self.later(after + 5 + late, Work::Word(*place, *result));
                    continue;
                }
                Some(Fault::Early) => {
                    self.later(after, Work::Word(*place, *result));
                    continue;
                }
                Some(Fault::LateNumber(wrong, late)) if wrong == at => {
                    self.later(after + 5 + late, Work::Word(*place, *result));
                    continue;
                }
                Some(Fault::Again(wrong, late)) if wrong == at => {
                    self.later(after + 5 + late, Work::Word(*place, !*result));
                    *result
                }
                _ => *result,
            };
            self.kernels.held.push((ends, *place, held));
        }
        self.kernels.before = results;
        match fault {
            Some(Fault::Stray(place, bits)) => {
                let memory = self.walk_ours(place);
                self.later(after, Work::Change(memory, bits));
            }
            Some(Fault::StrayInMemory(memory, bits)) => {
                self.later(after, Work::Change(memory, bits));
            }
            Some(Fault::Error(register, bits, _)) => self.later(1, Work::Raise(register, bits)),
            Some(Fault::Descriptor(word, bits)) => {
                let (memory, old) = descriptor[word as usize];
                self.later(after, Work::Word(memory, old ^ bits));
            }
            _ => {}
        }
        if self.kernels.writes_descriptors {
            let (memory, old) = descriptor[7];
            self.later(after, Work::Word(memory, old | 0x40));
        }
    }

    /// The CPU has the GPU's cache written to memory.
    pub fn flush_results(&mut self) {
        let now = self.now;
        if !self.kernels.written_back {
            return;
        }
        let held = core::mem::take(&mut self.kernels.held);
        let (done, rest): (Vec<_>, Vec<_>) = held.into_iter().partition(|(at, ..)| *at <= now);
        self.kernels.held = rest;
        for (_, place, word) in done {
            self.write_word(place, word);
        }
    }
}

#[test]
fn the_rounds_of_the_model_are_those_of_a_loop() {
    for x in [0, 1, 77, 1023] {
        let mut slow = x;
        for rounds in 0..300 {
            assert_eq!(after_rounds(x, rounds), slow);
            slow = slow.wrapping_mul(0x9e37_79b1).wrapping_add(1);
        }
    }
}
