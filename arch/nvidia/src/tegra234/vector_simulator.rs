// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The launches of steps 8 and 9 on the pretend Orin: part of `copy_simulator.rs`,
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
    /// Of a matrix product: made of another matrix or vector than it should.
    Other(Slip),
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
    /// It gives these bits for one result.
    Bits(usize, u32),
    /// It leaves these bits in a register, and ends or not.
    Error(u32, u32, bool),
    /// These bits of a word of its own descriptor.
    Descriptor(u64, u32),
    /// The time in its report is 0.
    NoClock,
    /// The GPU sees this part of the launch as it was before the CPU has
    /// written it for the last time.
    Stale(Part),
}

/// What a launch gets from a place that was used before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Descriptor,
    Bank,
    Commands,
    Input,
}

/// Launches that have places of their own, and entries of the ring. By our own
/// `design.md`: from then on they are used again.
const PLACES: u64 = 248;

/// What a matrix product can get wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slip {
    /// One row, from this column on by four, has the weights of the next four.
    Row(usize),
    /// Neighbours among the weights of a word changed places.
    Swapped,
    /// One weight of a row has the other sign, or its lowest bit changed.
    Sign(usize, usize),
    Lowest(usize, usize),
    /// Row after row in memory, not in panels.
    ByRows,
    /// This block of 128 rows wrote nothing.
    Block(usize),
    /// The vector that begins so many bytes later.
    Input(u64),
    /// What was at the vector's place before.
    OldInput,
    /// The sums are added in another order.
    Order,
}

/// Which kernel this code is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    Add,
    Last,
    Product,
}

pub struct Kernels {
    /// The code of the kernels that it knows.
    pub programs: Vec<(Vec<u8>, Program)>,
    /// How long `vector_add` takes, and 1000 rounds of `write_last`.
    pub add_takes: u64,
    pub rounds_take: u64,
    /// Bytes of weights that a matrix product reads in a microsecond.
    pub bytes_each: u64,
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
            // 204 MHz with 32 bytes each: what our board can do at most.
            bytes_each: 6528,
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
            (0x100e_8000, 0x100f_0000),
            (0x1010_0000, 0x1011_4000),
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
            let start = start + next % PLACES * bytes;
            (start..start + bytes).contains(&place)
        };
        // An old mark goes, and nothing else comes there.
        if (0x42_0000..0x43_0000).contains(&place) {
            return next >= PLACES && inside(0x42_0080, 64) && *new == [0; 64];
        }
        if (0x40_0000..0x40_1000).contains(&place) {
            let old = self.memory_line(line);
            let own = 0x40_0000 + (next + 2) % 512 * 8;
            return (0..64)
                .filter(|at| new[*at as usize] != old[*at as usize])
                .all(|at| (own..own + 8).contains(&(place + at)));
        }
        place >= 0x1009_0000
            || inside(0x1001_0000, 512)
            || inside(0x1003_1000, 256)
            || inside(0x41_0400, 128)
    }

    /// The same as it was before the last change by the CPU.
    fn stale_words_at(&self, place: u64, count: usize) -> Vec<(u64, u32)> {
        let words = self.words_at(place, count, false).into_iter();
        words.map(|(at, _)| (at, self.word_before(at))).collect()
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
                assert_eq!(place, 0x42_0080 + launch as u64 % PLACES * 64);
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

    fn weights(&self, place: u64, bytes: u64) -> Vec<u8> {
        let mut all = Vec::with_capacity(bytes as usize);
        for page in (place..place + bytes).step_by(4096) {
            let memory = self.shown(page, false);
            for line in (memory..memory + 4096).step_by(64) {
                all.extend(self.memory_line(line));
            }
        }
        all
    }

    /// `y = W * x`, by the comment of the kernel and by the PTX manual: panels
    /// of 32 rows, in each a word of four BF16 for each row, then the next four
    /// columns. Four sums with fused steps, then `(a + b) + (c + d)`.
    fn product(&self, places: [u64; 2], rows: usize, cols: usize, slip: Option<Slip>) -> Vec<u32> {
        assert_eq!([rows % 128, cols % 4], [0; 2]);
        let [weights, input] = places;
        assert_eq!([weights % 256, input % 16], [0; 2]);
        let weights = self.weights(weights, (rows * cols * 2) as u64);
        let input = match slip {
            Some(Slip::Input(later)) => input + later,
            _ => input,
        };
        let input = match slip {
            Some(Slip::OldInput) => self.stale_words_at(input, cols),
            _ => self.words_at(input, cols, false),
        };
        let input: Vec<f32> = input.iter().map(|(_, w)| f32::from_bits(*w)).collect();
        let row_of = |row: usize| {
            let mut sums = [0f32; 4];
            for (four, inputs) in input.chunks_exact(4).enumerate() {
                let panel = row / 32 * 32 * cols * 2;
                let mut at = panel + (four * 32 + row % 32) * 8;
                match slip {
                    Some(Slip::Row(wrong)) if wrong == row => {
                        at = panel + ((four + 1) % (cols / 4) * 32 + row % 32) * 8;
                    }
                    Some(Slip::ByRows) => at = (row * cols + four * 4) * 2,
                    _ => {}
                }
                for (i, x) in inputs.iter().enumerate() {
                    let place = at
                        + 2 * if slip == Some(Slip::Swapped) {
                            i ^ 1
                        } else {
                            i
                        };
                    let mut half = u16::from_le_bytes([weights[place], weights[place + 1]]);
                    half ^= match slip {
                        Some(Slip::Sign(r, c)) if (r, c) == (row, four * 4 + i) => 0x8000,
                        Some(Slip::Lowest(r, c)) if (r, c) == (row, four * 4 + i) => 1,
                        _ => 0,
                    };
                    sums[i] = f32::from_bits(u32::from(half) << 16).mul_add(*x, sums[i]);
                }
            }
            let [a, b, c, d] = sums;
            match slip {
                Some(Slip::Order) => ((a + b) + c) + d,
                _ => (a + b) + (c + d),
            }
            .to_bits()
        };
        (0..rows).map(row_of).collect()
    }

    /// Decode the descriptor, and do what the kernel does.
    fn start(&mut self, launch: usize, fault: Option<Fault>) {
        let place = self.kernels.descriptor;
        assert_eq!(place, 0x1003_1000 + launch as u64 % PLACES * 256);
        let is_stale = |part| fault == Some(Fault::Stale(part));
        let descriptor = if is_stale(Part::Descriptor) {
            self.stale_words_at(place, 64)
        } else {
            self.words_at(place, 64, true)
        };
        let bits = |first: u32, last: u32| {
            (first..=last).rev().fold(0u64, |value, bit| {
                let word = descriptor[bit as usize / 32].1;
                value << 1 | u64::from(word >> (bit % 32) & 1)
            })
        };
        assert_eq!([bits(576, 579), bits(580, 583)], [0, 3], "its version");
        let blocks = [bits(384, 415), bits(416, 431), bits(448, 463)];
        let threads = [bits(592, 607), bits(608, 623), bits(624, 639)];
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
            let words = if is_stale(Part::Bank) {
                self.stale_words_at(bank, 128)
            } else {
                self.words_at(bank, 128, false)
            };
            words.into_iter().map(|(_, word)| word).collect()
        };
        let grid = [threads[0], blocks[0]];
        let is_mixed = is_stale(Part::Bank) || is_stale(Part::Descriptor);
        if !is_mixed {
            assert_eq!([bank[0], bank[3]].map(u64::from), grid, "the bank's words");
        }
        assert_eq!([blocks[1], blocks[2], threads[1], threads[2]], [1; 4]);
        if program != Program::Product {
            assert_eq!(grid, [256, 4]);
        }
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
            Program::Product => {
                let [w, x, y] = [0x160, 0x168, 0x170].map(address);
                let (rows, cols) = (word(0x178), word(0x17c));
                // Each block does its own 128 rows, whatever the bank says.
                let rows = rows.min(blocks[0] as u32 * 128);
                assert!(is_mixed || grid == [128, u64::from(rows / 128)]);
                let slip = match fault {
                    Some(Fault::Other(slip)) => Some(slip),
                    Some(Fault::Stale(Part::Input)) => Some(Slip::OldInput),
                    _ => None,
                };
                let all = self.product([w, x], rows as usize, cols as usize, slip);
                let bytes = u64::from(rows) * u64::from(cols) * 2;
                let takes = 50 + bytes / self.kernels.bytes_each;
                (y, all, takes, [w, x, y].to_vec(), rows)
            }
        };
        self.kernels.launches.push((program, addresses, number));
        let places = self.words_at(output, results.len(), true);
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
                Some(Fault::Bits(wrong, bits)) if wrong == at => bits,
                Some(Fault::Old) => match self.kernels.before.get(at) {
                    Some(old) => *old,
                    None => continue,
                },
                Some(Fault::Other(Slip::Block(block))) if block == at / 128 => continue,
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
