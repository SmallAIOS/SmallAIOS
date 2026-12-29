// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The graphics engine of the pretend Orin with its FECS, from step 7 on: part
//! of `simulator.rs`, and like that one written from the documents and not with
//! the driver's constants. Its runlist, PBDMA and channel are in
//! `copy_simulator.rs`.
//!
//! At the start its registers read what our board said on 2026-12-29.
//!
//! It panics at whatever a driver must never do: a method for FECS while one is
//! open or with its old answer still there, a save before the bind, an instance
//! block whose page tables the GPU may know as others, a list before the
//! settings that it needs, a channel access or core register that is no
//! business of step 7, a change of memory that FECS uses.

use alloc::{collections::BTreeMap, vec::Vec};

use super::copy_simulator::{Copy, EVER};

/// What our board said, where it is not 0.
const BOARD: [(u32, u32); 32] = [
    (0x2_2430, 2),
    (0x2_2434, 4),
    (0x40_0088, 0xfe06_bfe7),
    (0x40_0080, 0x0030_03d2),
    (0x40_64c0, 0x8040_0280),
    (0x41_980c, 0x10),
    (0x41_be08, 0x24),
    (0x41_9bd8, 0x33f),
    (0x41_9ba4, 0x003d_07eb),
    (0x41_9c04, 0x6f0),
    (0x50_4728, 0x0781_eb60),
    (0x50_472c, 0x1174),
    (0x40_4000, 0x8000_0000),
    (0x40_013c, 0x0079_01d3),
    (0x40_0704, 0x8000_0000),
    (0x40_41b0, 0x0020_0000),
    (0x40_4194, 0x0100_0700),
    (0x40_4490, 0x8000_0000),
    (0x40_4600, 0x8000_0000),
    (0x40_5840, 0x8000_0000),
    (0x40_5a14, 0x8000_0000),
    (0x40_6018, 0x8000_0000),
    (0x40_8030, 0x8000_0000),
    (0x50_43f0, 0x8440_7ffe),
    (0x40_9614, 0x110),
    (0x41_a614, 0xa20),
    // After steps 3 and 5, not from the probe.
    (0x40_0700, 0),
    (0x40_9800, 0x7_d500),
    (0x40_9100, 0x60),
    (0x41_a100, 0x60),
    (0x50_0c30, 5),
    (0x50_0c34, 0xa),
];

/// Those that read 0, but for the four TPCs and eight SMs.
const ZEROS: [u32; 34] = [
    0x10_0cc4, 0x40_4170, 0x40_0108, 0x40_7020, 0x50_2c90, 0x40_0604, 0x40_060c, 0x40_0380,
    0x40_0384, 0x40_0390, 0x40_0110, 0x40_0118, 0x40_0144, 0x40_0130, 0x40_0138, 0x40_0708,
    0x40_070c, 0x40_0710, 0x40_4494, 0x40_7054, 0x50_1424, 0x50_2c80, 0x50_2c84, 0x50_2c88,
    0x50_2c8c, 0x50_2c98, 0x50_2c9c, 0x40_0100, 0x40_9818, 0x40_9b00, 0x40_9c18, 0x40_914c,
    0x40_9400, 0x40_9420,
];
const OF_TPC: [u32; 2] = [0x50_4500, 0x50_4508];
const OF_SM: [u32; 7] = [
    0x50_4700, 0x50_4708, 0x50_470c, 0x50_4730, 0x50_4734, 0x50_4738, 0x50_473c,
];

const SAVED: [(u64, u32); 5] = [
    (0xfc, 0x600d_c0de),
    (0x100, 0xdead_ce11),
    (0x1fc, 0xface_b00c),
    (0x200, 0x0baf_f1ed),
    (0x2fc, 0xca5c_aded),
];

/// How FECS answers one method.
#[derive(Debug, Clone, Copy)]
pub struct Answer {
    pub after: u64,
    pub bits: u32,
}

pub struct Engine {
    /// What the registers read now.
    pub values: BTreeMap<u32, u32>,
    pub bind: Answer,
    pub save: Answer,
    /// FECS's error word once it has answered.
    pub error: u32,
    /// How often the engine still works after "go idle", and after another
    /// bundle, and how often the front end's power is not yet there.
    pub idle: u32,
    pub taken: u32,
    pub power: u32,
    /// The engine hangs at this bundle, counted over all lists.
    pub hangs_at: Option<usize>,
    /// It hangs once this register is written.
    pub hangs_with: Option<u32>,
    /// Marks that FECS leaves out, whether there is an image behind them, and a
    /// word that it writes behind the end.
    pub leaves_out: Vec<usize>,
    pub is_empty: bool,
    pub goes_beyond: bool,
    /// It says in the first instance block what kind of state it has saved.
    pub sets_kind: bool,
    /// Marks that are there before it saves.
    pub early_marks: usize,
    /// Changes of the first context's memory once it has answered the save, by
    /// the address in its tables and the byte's bits.
    pub strays: Vec<(u64, u8)>,

    /// Everything that was handed to a port, in the order of its lists.
    pub registers: Vec<(u32, u32)>,
    pub bundles: Vec<(u32, [u32; 2])>,
    pub methods: Vec<(u32, u32)>,
    pub asked: Vec<u32>,
    value: [u32; 2],
    method: u32,
    argument: u32,
    open: Option<(u64, u32)>,
    first: Option<First>,
    held: Vec<(u32, u32)>,
    busy: (u32, u32),
    hangs: bool,
}

/// What FECS finds from the instance block.
#[derive(Debug, Clone, Copy)]
struct First {
    block: u64,
    root: u64,
    image: u64,
}

impl Engine {
    pub fn new() -> Self {
        let tpcs = |first: u32| (0..4).map(move |tpc| first + tpc * 0x800);
        let zeros = ZEROS.into_iter().chain(OF_TPC.into_iter().flat_map(tpcs));
        let sms = OF_SM.into_iter().flat_map(|r| [r, r + 0x80]).flat_map(tpcs);
        let zeros = zeros.chain(sms).map(|register| (register, 0));
        Self {
            values: zeros.chain(BOARD).collect(),
            bind: Answer {
                after: 500,
                bits: 0x10,
            },
            save: Answer {
                after: 2000,
                bits: 1,
            },
            error: 0,
            idle: 2,
            taken: 1,
            power: 1,
            hangs_at: None,
            hangs_with: None,
            leaves_out: Vec::new(),
            is_empty: false,
            goes_beyond: false,
            sets_kind: false,
            early_marks: 0,
            strays: Vec::new(),
            registers: Vec::new(),
            bundles: Vec::new(),
            methods: Vec::new(),
            asked: Vec::new(),
            value: [0; 2],
            method: 0,
            argument: 0,
            open: None,
            first: None,
            held: Vec::new(),
            busy: (0, 0),
            hangs: false,
        }
    }

    pub fn set(&mut self, register: u32, value: u32) {
        self.values.insert(register, value);
    }

    fn value(&self, register: u32) -> u32 {
        self.values[&register]
    }

    /// FECS does what it was asked for, once its time has come.
    fn go_on(&mut self, now: u64, copy: &mut Copy) {
        let Some((_, method)) = self.open.take_if(|(at, _)| *at <= now) else {
            return;
        };
        let answer = if method == 3 { self.bind } else { self.save };
        let done = answer.bits & if method == 3 { 0x20 } else { 2 } == 0;
        *self.values.get_mut(&0x40_9800).unwrap() |= answer.bits;
        self.set(0x40_9818, self.error);
        let Some(first) = self.first.filter(|_| done) else {
            return;
        };
        if method == 3 {
            for (at, mark) in SAVED.into_iter().take(self.early_marks) {
                copy.write_word(first.image + at, mark);
            }
            return;
        }
        if !self.is_empty {
            // Something in each page, and in all of the head.
            let head = (0x20..0x300).step_by(4).filter(|at| *at != 0x60);
            for at in head.chain((0x300..0x7_d500).step_by(4096 - 64)) {
                copy.write_word(first.image + at, (at as u32).wrapping_mul(0x9e37_79b9) | 9);
            }
            copy.write_word(first.image + 0x7_d4fc, 0x1234_5678);
        }
        for (number, (at, mark)) in SAVED.into_iter().enumerate() {
            let left_out = self.leaves_out.contains(&number);
            copy.write_word(first.image + at, if left_out { 0 } else { mark });
        }
        if self.goes_beyond {
            copy.write_word(first.image + 0x7_d500, 5);
        }
        if self.sets_kind {
            let word = copy.word(first.block + 0x210);
            copy.write_word(first.block + 0x210, word | 8);
        }
        for (place, bits) in &self.strays {
            let (memory, _) = copy.walk(first.root, *place).unwrap();
            copy.write_byte(memory, |byte| byte ^ bits);
        }
        copy.is_saved = true;
        copy.guarded.push((first.image, 0x7_d500));
        self.set(0x40_9b00, self.argument);
    }

    /// A register, or `None` if it is none of these.
    pub fn read(&mut self, offset: u32, now: u64, copy: &mut Copy) -> Option<u32> {
        self.go_on(now, copy);
        let own = *self.values.get(&offset)?;
        let own = match offset {
            0x40_0700 => {
                let (all, bundle) = &mut self.busy;
                let busy = |left: &mut u32| {
                    let busy = *left > 0;
                    *left -= u32::from(busy);
                    u32::from(busy || self.hangs)
                };
                own | busy(all) | busy(bundle) << 2 | u32::from(copy.kernel_runs())
            }
            0x40_4170 if own & 0x10 != 0 => {
                let left = &mut self.power;
                if *left == 0 {
                    self.set(offset, own & !0x10);
                    return Some(own & !0x10);
                }
                *left -= u32::from(*left != u32::MAX);
                own
            }
            0x40_9b00 if copy.doorbells > 0 => 0xb000_1234,
            _ => own,
        };
        Some((own | copy.raised(offset)) ^ copy.stays(offset))
    }

    /// Returns whether this register is one of these.
    pub fn write(&mut self, offset: u32, value: u32, now: u64, copy: &mut Copy) -> bool {
        if !matches!(offset, 0x40_0000..0x60_0000) {
            return false;
        }
        self.go_on(now, copy);
        let is_busy = self.busy != (0, 0) || self.hangs;
        self.hangs |= self.hangs_with == Some(offset);
        match offset {
            0x40_0500 | 0x40_0100 | 0x40_0108 | 0x40_013c | 0x40_0138 | 0x40_0130 => {
                panic!("{offset:#x} := {value:#x} is no business of step 7")
            }
            0x40_9500 => self.argument = value,
            0x40_9504 => self.ask(value, now, copy),
            0x40_9800 => {
                assert_eq!(value & !self.value(offset), 0, "sets a bit of FECS's");
                self.set(offset, value);
            }
            0x40_9b00 => {
                assert_eq!(value, 0);
                self.set(offset, value);
            }
            0x40_9614 | 0x41_a614 => {
                assert_eq!(self.value(0x40_4170), 2, "without the front end's power");
                self.held.push((offset, value));
                self.set(offset, value);
            }
            0x40_9c24 => assert_eq!(value, 0x7f_0003),
            0x40_9000..0x40_a000 | 0x41_a000..0x41_b000 => {
                panic!("{offset:#x} := {value:#x} is the cores' own")
            }
            0x40_0204 => self.value[0] = value,
            0x40_020c => self.value[1] = value,
            0x40_0200 => {
                assert!(!is_busy, "a bundle before the last was taken");
                self.bundle(value);
            }
            0x40_448c => self.method = value,
            0x40_4488 => {
                assert_eq!(value >> 31, 1);
                assert_eq!(self.bundles.len(), LISTS, "methods come after the bundles");
                self.methods.push((value, self.method));
            }
            0x41_9ea8 => self.set(0x50_4728, value),
            0x41_9eac => self.set(0x50_472c, value),
            _ => {
                self.registers.push((offset, value));
                self.values.insert(offset, value);
            }
        }
        true
    }

    fn bundle(&mut self, address: u32) {
        let number = self.bundles.len();
        if number == 0 {
            // Without its buffers, or with limits, the engine would hang.
            for register in [
                0x40_8004, 0x40_800c, 0x40_8070, 0x41_8810, 0x41_8e24, 0x41_9004, 0x41_9034,
                0x41_9848, 0x41_9c2c, 0x41_9e00, 0x41_9e04,
            ] {
                assert_ne!(self.value(register), 0, "{register:#x} is not set");
            }
            assert_eq!([self.value(0x40_4154), self.value(0x40_4160)], [0; 2]);
            assert_eq!(self.value(0x40_0208), 0x8000_0000);
            assert_eq!(self.value(0x40_0088) & 0x6_0000, 0);
        }
        self.bundles.push((address, self.value));
        self.hangs |= self.hangs_at == Some(number);
        self.busy = (0, self.taken);
        if address & 0xffff == 0xe100 {
            self.busy.0 = self.idle;
        }
    }

    fn ask(&mut self, method: u32, now: u64, copy: &mut Copy) {
        assert!(self.open.is_none(), "FECS is asked twice");
        assert!(
            self.asked.len() < 2,
            "FECS is asked again after the save, or after no answer"
        );
        self.asked.push(method);
        assert_eq!(self.argument >> 28, 0xb);
        let block = u64::from(self.argument & 0x0fff_ffff) << 12;
        let answer = match method {
            3 => {
                assert_eq!(self.value(0x40_9800) & 0x30, 0, "the old answer");
                let reset = [
                    (0x40_9614, 0x10),
                    (0x41_a614, 0x20),
                    (0x40_9614, 0x110),
                    (0x41_a614, 0xa20),
                ];
                assert_eq!(self.held, reset);
                assert_eq!(self.value(0x40_4170), 0, "the front end's power");
                self.first = Some(find(block, copy));
                self.bind
            }
            9 => {
                assert_eq!(self.value(0x40_9800) & 3, 0, "the old answer");
                assert_eq!(self.asked, [3, 9], "a save before the bind");
                assert_eq!((self.bundles.len(), self.methods.len()), (LISTS, 1701));
                assert!(self.busy == (0, 0) && !self.hangs);
                assert_eq!(self.value(0x40_0208), 0);
                assert_eq!(self.value(0x40_4154), 0x1800);
                assert_eq!(self.value(0x40_4160), 0x40);
                assert_eq!(self.value(0x40_0088) & 0x6_0000, 0x6_0000);
                let first = find(block, copy);
                assert_eq!(copy.word(first.image + 0x1c), 1, "with a depth buffer");
                assert_eq!(copy.word(first.image + 0x10), 34);
                copy.guarded.push((first.image, 128));
                self.save
            }
            _ => panic!("FECS does not know the method {method}"),
        };
        if answer.after != EVER {
            self.open = Some((now + answer.after, method));
        }
    }
}

/// Bundles of lists 4, 28 and 34: the second but for its last one goes to each
/// of 64 subcontexts.
const LISTS: usize = 935 + 21 * 64 + 1 + 67;

/// From the instance block through the tables to header and image.
fn find(block: u64, copy: &mut Copy) -> First {
    assert_eq!(copy.word(block + 0x20c), 0xcafe_ca11);
    let root = copy.long(block + 0x200) >> 12 << 12;
    assert!(copy.has_forgotten(root), "old page tables of the context");
    let shown = |place| copy.walk(root, place).expect("nothing there").0;
    let pointer = copy.long(block + 0x210);
    assert_eq!(pointer & 0xfff, 4, "not the GPU's address");
    let header = shown(pointer & !0xfff);
    assert_eq!(copy.word(header + 0xc), 0x21);
    let long =
        |high, low| u64::from(copy.word(header + high)) << 32 | copy.word(header + low) as u64;
    let image = shown(long(0x78, 0x7c));
    let patches = shown(long(0x18, 0x14));
    assert_eq!(long(0xa8, 0xa4), 0x850_0000);
    // Everything that the tables show belongs to FECS and the engine now. Of
    // the image the CPU may still write the first lines, once before the save.
    if copy.guarded.is_empty() {
        let mut pages = copy.pages(root);
        assert!(pages.contains(&patches));
        pages.retain(|page| *page != image);
        copy.guarded = pages.into_iter().map(|page| (page, 4096)).collect();
        copy.guarded.push((image + 128, 4096 - 128));
        copy.guarded.extend([(block, 4096), (root, 4096)]);
    }
    First { block, root, image }
}
