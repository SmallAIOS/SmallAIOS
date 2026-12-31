// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Which units this GPU has, as the graphics engine must be told in step 7,
//! twice: before its first context and while that is made. NVIDIA calls it the
//! floorsweeping state.
//!
//! Only arithmetic: parts in, a list of register changes and writes out.
//! Nothing here can reach a register, and nobody may yet write these.

use super::falcons;
use super::regs;

const TPCS: usize = regs::TPC_COUNT as usize;
const PES: usize = regs::PES_COUNT as usize;

/// The parts of GPC 0, the only one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Parts {
    /// The TPCs of each PES, by bit.
    masks: [u32; PES],
    /// For each number of a TPC its bit in the masks, and its place, which
    /// counts PES by PES.
    bits: [u32; TPCS],
    places: [u32; TPCS],
}

impl Parts {
    /// From what step 5 has read: the PES in use, the TPCs of each, and the
    /// place of each TPC by its number.
    ///
    /// Refused are parts other than those of our board: for no others was the
    /// result compared with a second source.
    pub fn known(pes: u32, masks: [u32; PES], places: [u32; TPCS]) -> Result<Self, &'static str> {
        let known = [regs::KNOWN_TPCS_0, regs::KNOWN_TPCS_1];
        if pes != regs::KNOWN_PES || masks != known {
            return Err("a GPC with other parts than the one we know");
        }
        if falcons::places(masks) != Some(places) {
            return Err("the TPCs are at other places than their PES say");
        }
        Self::of(masks, places).ok_or("the TPCs have no order")
    }

    /// Any four TPCs of two PES. None if they are not four, or a place is
    /// there twice.
    pub(super) fn of(masks: [u32; PES], places: [u32; TPCS]) -> Option<Self> {
        let all = (1 << regs::TPC_COUNT) - 1;
        if masks[0] ^ masks[1] != all || masks[0] & masks[1] != 0 {
            return None;
        }
        // The bits in the order of the places: PES by PES.
        let mut by_place = masks
            .iter()
            .flat_map(|mask| (0..regs::TPC_COUNT).filter(move |bit| mask >> bit & 1 == 1));
        let mut bits = [None; TPCS];
        for place in 0..regs::TPC_COUNT {
            let bit = by_place.next()?;
            let number = places.iter().position(|other| *other == place)?;
            *bits.get_mut(number)? = Some(bit);
        }
        let [Some(a), Some(b), Some(c), Some(d)] = bits else {
            return None;
        };
        Some(Self {
            masks,
            bits: [a, b, c, d],
            places,
        })
    }

    /// How many TPCs each PES has.
    pub fn tpcs(&self) -> [u32; PES] {
        self.masks.map(u32::count_ones)
    }
}

/// One access, in the order in which they are done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    /// Read, clear these bits, set those, and write. An error answer is not a
    /// value to change: whoever reads must look for one.
    Change {
        register: u32,
        clear: u32,
        set: u32,
    },
    Write {
        register: u32,
        value: u32,
    },
}

impl Step {
    pub const fn register(self) -> u32 {
        match self {
            Self::Change { register, .. } | Self::Write { register, .. } => register,
        }
    }

    /// What to write, when the register has this value.
    pub const fn value(self, old: u32) -> u32 {
        match self {
            Self::Change { clear, set, .. } => old & !clear | set,
            Self::Write { value, .. } => value,
        }
    }
}

/// 4 changes and 56 writes.
pub(super) const STEPS: usize = 60;

const NOTHING: Step = Step::Write {
    register: 0,
    value: 0,
};

struct List {
    all: [Step; STEPS],
    count: usize,
}

impl List {
    fn push(&mut self, step: Step) {
        // The constants say how many come, and a test counts them.
        if let Some(free) = self.all.get_mut(self.count) {
            *free = step;
        }
        self.count += 1;
    }

    fn change(&mut self, register: regs::Register, clear: u32, set: u32) {
        self.push(Step::Change {
            register: register.offset(),
            clear,
            set,
        });
    }

    fn write(&mut self, register: u32, value: u32) {
        self.push(Step::Write { register, value });
    }

    /// Words that follow one another, the first one with this value, all
    /// others 0.
    fn row(&mut self, register: u32, words: u32, first: u32) {
        for word in 0..words {
            self.write(register + 4 * word, if word == 0 { first } else { 0 });
        }
    }
}

/// Everything, in the order of NVIDIA's driver.
pub(super) fn steps(parts: &Parts) -> [Step; STEPS] {
    let mut list = List {
        all: [NOTHING; STEPS],
        count: 0,
    };
    list.change(regs::SM_TEXIO, regs::RANGE_CHECK_MASK, regs::RANGE_CHECK);
    list.change(regs::SM_DISPATCH, regs::SUPPRESS_MASK, regs::SUPPRESS_OFF);
    list.change(regs::GR_DEBUG_0, regs::SLOW_DRAIN, regs::SLOW_DRAIN);
    list.change(regs::MPC_DEBUG, regs::SKEW, 0);

    for (number, place) in (0..).zip(parts.places) {
        let tpc = regs::TPC_NUMBER.offset() + place * regs::TPC_STRIDE;
        list.write(tpc, number);
        list.write(regs::TPC_NUMBER_IN_GPC.offset() + place * 4, number);
    }

    // One GPC, so all others have none, and all tiles are its own, number 0.
    let count = regs::TPC_COUNT;
    list.row(regs::PD_COUNTS, regs::COUNTS_WORDS, count);
    list.row(regs::DS_COUNTS, regs::COUNTS_WORDS, count);
    let form = regs::MAP_ROW_OFFSET | count << regs::MAP_ENTRIES_SHIFT;
    list.write(regs::SETUP_MAP_FORM, form);
    for word in 0..regs::MAP_WORDS {
        for map in [regs::SETUP_MAP, regs::PES_MAP, regs::RASTER_MAP] {
            list.write(map + word * 4, 0);
        }
    }
    list.write(regs::PES_MAP_FORM, form);
    for word in 0..regs::POWERS_WORDS {
        // Four in a word, from 2 to the power of 1 on.
        let powers = (0..4).fold(0, |all, at| {
            all | ((1 << (1 + word * 4 + at)) % count) << (at * 8)
        });
        list.write(regs::PES_MAP_POWERS + word * 4, powers);
    }
    list.write(regs::RASTER_MAP_FORM, form);
    list.row(regs::SKIP_TABLE, regs::SKIP_WORDS, 0);

    // Here a TPC is a bit of the masks, and not a place.
    list.write(regs::CWD_COUNTS, 1 | count << regs::CWD_TPCS_SHIFT);
    let of_numbers = (0..).zip(parts.bits);
    let (tpcs, numbers) = of_numbers.fold((0, 0), |(tpcs, numbers), (number, bit): (u32, _)| {
        (tpcs | bit << (number * 8), numbers | number << (bit * 8))
    });
    list.write(regs::CWD_TPCS, tpcs);
    list.row(regs::CWD_NUMBERS, regs::CWD_NUMBERS_WORDS, numbers);
    list.all
}

/// One write of [`steps`] for the window. Only [`writes`] makes one.
#[derive(Debug)]
pub(super) struct PartWrite {
    register: u32,
    value: u32,
}

impl PartWrite {
    pub const fn get(&self) -> (u32, u32) {
        (self.register, self.value)
    }
}

/// The first part of [`steps`]: the registers of which only some bits change,
/// with the bits to clear and those to set.
pub(super) fn changes(parts: &Parts) -> impl Iterator<Item = (regs::Register, u32, u32)> {
    let registers = [
        regs::SM_TEXIO_SET,
        regs::SM_DISPATCH_SET,
        regs::GR_DEBUG_0_SET,
        regs::MPC_DEBUG_SET,
    ];
    steps(parts).into_iter().filter_map(move |step| match step {
        Step::Change {
            register,
            clear,
            set,
        } => {
            let known = registers.iter().find(|known| known.offset() == register);
            known.map(|known| (*known, clear, set))
        }
        Step::Write { .. } => None,
    })
}

/// The rest of it, in its order.
pub(super) fn writes(parts: &Parts) -> impl Iterator<Item = PartWrite> {
    steps(parts).into_iter().filter_map(|step| match step {
        Step::Change { .. } => None,
        Step::Write { register, value } => Some(PartWrite { register, value }),
    })
}
