// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The memory of step 7 against words worked out by hand, against the second
//! reader, and against a FECS that knows one address and finds the rest.

use alloc::{vec, vec::Vec};

use super::channel::Contents;
use super::channel_run::ChannelMemory;
use super::context::{build, Built, Wanted, NAMES};
use super::context_walk::{
    BeforeSave, CheckedChannel, CheckedContext, Outside, SavedImage, Work, Wrong,
};
use super::finish::{finish, Hands};
use super::floorsweep::{steps, Parts, Step};
use super::image_tests::{invented, usual};
use super::launch::{self, Argument, Asked};
use super::launch_walk::Idle;
use super::page_tables::{Rights, Tables};
use super::region::tests::{lend, memory_at, unmap, window, written_after_a_read};
use super::region::{Ours, Region, PAGE, SIZE};
use super::regs::{self, Register};

/// What our board said in step 5.
const IMAGE_BYTES: u32 = 0x7_d500;
const PLACES: [u32; 4] = [3, 1, 2, 0];
const SEED: Contents = Contents::new(0x7ea5);

fn ours() -> Parts {
    Parts::known(3, [0x5, 0xa], PLACES).unwrap()
}

/// Invented: three TPCs at the first PES, one at the second.
fn uneven() -> Parts {
    Parts::of([0x7, 0x8], [2, 1, 3, 0]).unwrap()
}

fn no_clean(_: Ours) {}

fn wanted(parts: &Parts) -> Wanted<'_> {
    Wanted {
        image_bytes: IMAGE_BYTES,
        parts,
        contents: SEED,
        more_pages: 0,
    }
}

/// The region, for the check of the places.
fn inside(region: &Region) -> (u64, u64) {
    (region.base(), region.base() + SIZE)
}

fn outside(inside: (u64, u64)) -> Outside<'static> {
    Outside {
        inside,
        before: &[],
        work: &[],
    }
}

/// Memory of a region, whoever owns it by Rust's rules.
fn peek(address: u64) -> u32 {
    // SAFETY: the callers pass addresses in a region that they hold.
    unsafe { (address as *const u32).read_volatile() }
}

fn poke(address: u64, value: u32) {
    // SAFETY: as above.
    unsafe { (address as *mut u32).write_volatile(value) }
}

fn long(address: u64) -> u64 {
    u64::from(peek(address)) | u64::from(peek(address + 4)) << 32
}

/// Memory at the GPU's address, by the tables at `root`, and the last entry.
fn translate(root: u64, place: u64) -> Option<(u64, u64)> {
    let mut table = root;
    for (shift, mask, bytes) in [(47, 3, 8), (38, 0x1ff, 8), (29, 0x1ff, 8), (21, 0xff, 16)] {
        // The second half of an entry of 16 bytes is for small pages.
        let entry = long(table + (place >> shift & mask) * bytes + bytes - 8);
        if entry == 0 {
            return None;
        }
        table = (entry >> 8 & 0x1ff_ffff) << 12;
    }
    let entry = long(table + (place >> 12 & 0x1ff) * 8);
    (entry & 1 == 1).then_some(((entry >> 8 & 0x1ff_ffff) << 12 | place & 0xfff, entry))
}

/// Address of each piece, in the order of the names.
fn addresses(built: &Built) -> [u64; NAMES.len()] {
    built.pieces.each().map(|piece| piece.address())
}

/// All words of a piece that are not 0.
fn used(address: u64, bytes: u64) -> Vec<(usize, u32)> {
    (0..bytes / 4)
        .map(|at| (at as usize * 4, peek(address + at * 4)))
        .filter(|(_, word)| *word != 0)
        .collect()
}

/// FECS, as far as step 7 shows it: gets the address of an instance block, and
/// writes only into what it finds from there.
struct Fecs {
    header: u64,
    image: u64,
    patches: u64,
}

impl Fecs {
    fn bind(block: u64) -> Self {
        assert_eq!(peek(block + 0x20c), 0xcafe_ca11);
        let root = long(block + 0x200) & !0xfff;
        let find = |place| translate(root, place).expect("nothing there").0;
        let pointer = peek(block + 0x210);
        assert_eq!(pointer & 0xfff, 4, "not a virtual address");
        let header = find(u64::from(pointer & !0xfff) | u64::from(peek(block + 0x214)) << 32);
        assert_eq!(peek(header + 0xc), 0x21);
        let image = find(u64::from(peek(header + 0x78)) << 32 | u64::from(peek(header + 0x7c)));
        let patches = find(long(header + 0x14));
        assert_eq!(long(header + 0xa4), 0x850_0000);
        Self {
            header,
            image,
            patches,
        }
    }

    /// Apply the patches: what the registers get.
    fn patched(&self) -> Vec<(u32, u32)> {
        let count = u64::from(peek(self.image + 0x10));
        (0..count)
            .map(|n| (peek(self.patches + n * 8), peek(self.patches + n * 8 + 4)))
            .collect()
    }

    /// Noise everywhere, then the marks.
    fn save(&self, bytes: u32) {
        let mut noise = 0x9e37_79b9u32;
        for at in (0x20..u64::from(bytes)).step_by(4) {
            noise = noise.wrapping_mul(0x0019_660d).wrapping_add(0x3c6e_f35f);
            if ![0x60, 0x10].contains(&at) {
                // Bit 3 as well: it must be cleared in the copy's word 0x3c.
                poke(self.image + at, noise | 9);
            }
        }
        for (at, word) in marks() {
            poke(self.image + at as u64, word);
        }
    }
}

fn marks() -> [(usize, u32); 5] {
    [
        (regs::SAVED_1_AT, regs::SAVED_1),
        (regs::SAVED_2_AT, regs::SAVED_2),
        (regs::SAVED_3_AT, regs::SAVED_3),
        (regs::SAVED_4_AT, regs::SAVED_4),
        (regs::SAVED_5_AT, regs::SAVED_5),
    ]
}

/// Memory that is ready for FECS, and the address of each piece.
fn with_context(work: impl FnOnce(CheckedContext, [u64; NAMES.len()], Outside<'static>)) {
    lend(|mut region| {
        let outside = outside(inside(&region));
        let parts = ours();
        let built = build(&mut region, wanted(&parts)).unwrap();
        let at = addresses(&built);
        let context = CheckedContext::check(built, &parts, outside, no_clean).unwrap();
        work(context, at, outside);
    });
}

fn save(mut context: CheckedContext) -> Result<SavedImage, Wrong> {
    let fecs = Fecs::bind(context.block());
    context.prepare_save(no_clean).unwrap();
    fecs.save(IMAGE_BYTES);
    context.saved(no_clean)
}

fn with_channel(work: impl FnOnce(CheckedChannel, [u64; NAMES.len()], Outside<'static>)) {
    with_context(|context, at, outside| {
        let channel = save(context).unwrap().copy(outside, no_clean).unwrap();
        work(channel, at, outside);
    });
}

const BLOCK: usize = 0;
const INSTANCE: usize = 1;
const USER: usize = 2;
const RUNLIST: usize = 3;
const RING: usize = 4;
const COMMANDS: usize = 5;
const MARKS: usize = 6;
const HEADERS: usize = 7;
const PATCHES: usize = 9;
const IMAGES: usize = 11;
const BUNDLES: usize = 13;
const POOL: usize = 14;
const ACCESS_MAP: usize = 17;

/// Section 4.6 of the plan.
pub(super) const PAIRS: [(u32, u32); 34] = [
    (0x40800c, 0x0008_0400),
    (0x408010, 0x8000_0000),
    (0x419004, 0x0008_0400),
    (0x419008, 0),
    (0x408004, 0x0008_0200),
    (0x408008, 0x8000_0030),
    (0x418e24, 0x0008_0200),
    (0x418e28, 0x8000_0030),
    (0x4064c8, 0x0180_0480),
    (0x418810, 0x8000_8200),
    (0x419848, 0x1000_8200),
    (0x419c2c, 0x1000_8200),
    (0x419c2c, 0x1000_8200),
    (0x419e00, 0x0000_8200),
    (0x419e04, 0x8000_2000),
    (0x405830, 0x800),
    (0x40585c, 0x800),
    (0x4064c4, 0x0200_ffff),
    (0x5030c0, 0x1000),
    (0x5030f4, 0x2000),
    (0x5030f0, 0x1000),
    (0x5030e4, 0x1000),
    (0x5030f8, 0),
    (0x418ea0, 0x1000),
    (0x5032c0, 0x1000),
    (0x5032f4, 0x3000),
    (0x5032f0, 0x1000),
    (0x5032e4, 0x1000),
    (0x5032f8, 0x1000),
    (0x418ea4, 0x1000),
    (0x408070, 0x0008_4000),
    (0x408074, 0x800),
    (0x419034, 0x0008_4000),
    (0x408078, 0),
];

/// Pairs 19 to 30 for three TPCs and one: 0x1800 and 0x800 units each of
/// alpha, from 0 on, and of beta, from 0x2000 on.
const UNEVEN: [(u32, u32); 12] = [
    (0x5030c0, 0x1800),
    (0x5030f4, 0x2000),
    (0x5030f0, 0x1800),
    (0x5030e4, 0x1800),
    (0x5030f8, 0),
    (0x418ea0, 0x1800),
    (0x5032c0, 0x800),
    (0x5032f4, 0x3800),
    (0x5032f0, 0x800),
    (0x5032e4, 0x800),
    (0x5032f8, 0x1800),
    (0x418ea4, 0x800),
];

fn pairs_at(address: u64) -> Vec<(u32, u32)> {
    let count = PAGE / 8;
    let all = (0..count).map(|n| (peek(address + n * 8), peek(address + n * 8 + 4)));
    all.collect()
}

#[test]
fn the_34_writes_are_those_of_the_plan() {
    with_context(|context, at, _| {
        assert_eq!(context.pairs().collect::<Vec<_>>(), PAIRS);
        for patches in [at[PATCHES], at[PATCHES + 1]] {
            let all = pairs_at(patches);
            assert_eq!(all[..34], PAIRS);
            assert!(all[34..].iter().all(|pair| *pair == (0, 0)));
        }
        assert_eq!(Fecs::bind(at[BLOCK]).patched(), PAIRS);
        assert_eq!(Fecs::bind(at[BLOCK]).patches, at[PATCHES]);
        assert_eq!(Fecs::bind(at[BLOCK]).header, at[HEADERS]);
        assert_eq!(Fecs::bind(at[INSTANCE]).image, at[IMAGES + 1]);
    });
    lend(|mut region| {
        let outside = outside(inside(&region));
        let parts = uneven();
        let built = build(&mut region, wanted(&parts)).unwrap();
        let other = CheckedContext::check(built, &parts, outside, no_clean).unwrap();
        let mut expected = PAIRS;
        expected[18..30].copy_from_slice(&UNEVEN);
        assert_eq!(other.pairs().collect::<Vec<_>>(), expected);
    });
}

/// The second reader works the values out from the parts itself.
#[test]
fn the_writes_for_other_parts_are_refused() {
    lend(|mut region| {
        let outside = outside(inside(&region));
        let built = build(&mut region, wanted(&uneven())).unwrap();
        let wrong = CheckedContext::check(built, &ours(), outside, no_clean).unwrap_err();
        assert_eq!(wrong, Wrong::Pair(19, "another number"));
    });
}

const WRITES: [(u32, u32); 37] = [
    (0x406028, 4),
    (0x40602c, 0),
    (0x406030, 0),
    (0x406034, 0),
    (0x405870, 4),
    (0x405874, 0),
    (0x405878, 0),
    (0x40587c, 0),
    (0x418bb8, 0x403),
    (0x418b08, 0),
    (0x41bf00, 0),
    (0x40780c, 0),
    (0x418b0c, 0),
    (0x41bf04, 0),
    (0x407810, 0),
    (0x41bfd0, 0x403),
    (0x41bfb0, 2),
    (0x41bfb4, 0),
    (0x41bfb8, 0),
    (0x41bfbc, 0),
    (0x41bfc0, 0),
    (0x4078bc, 0x403),
    (0x4064d0, 0),
    (0x4064d4, 0),
    (0x4064d8, 0),
    (0x4064dc, 0),
    (0x4064e0, 0),
    (0x4064e4, 0),
    (0x4064e8, 0),
    (0x4064ec, 0),
    (0x405b00, 0x401),
    (0x405b60, 0x0001_0203),
    (0x405ba0, 0x0001_0203),
    (0x405ba4, 0),
    (0x405ba8, 0),
    (0x405bac, 0),
    (0x405bb0, 0),
];

/// Section 5.3 of the plan.
pub(super) fn floorsweeping(numbers: [(u32, u32); 8], tpcs: u32, of_tpcs: u32) -> Vec<Step> {
    let change = |register, clear, set| Step::Change {
        register,
        clear,
        set,
    };
    let write = |(register, value)| Step::Write { register, value };
    let mut all = vec![
        change(0x419bd8, 0x700, 0x100),
        change(0x419ba4, 0x1800, 0x1000),
        change(0x400080, 0x800, 0x800),
        change(0x419c04, 0x2000, 0),
    ];
    all.extend(numbers.map(write));
    all.extend(WRITES.map(|(register, value)| {
        write(match register {
            0x405b60 => (register, tpcs),
            0x405ba0 => (register, of_tpcs),
            _ => (register, value),
        })
    }));
    all.extend((0x405bb4..=0x405bdc).step_by(4).map(|r| write((r, 0))));
    all
}

#[test]
fn the_units_are_told_as_in_the_plan() {
    let ours_by_hand = [
        (0x505e08, 0),
        (0x500c1c, 0),
        (0x504e08, 1),
        (0x500c14, 1),
        (0x505608, 2),
        (0x500c18, 2),
        (0x504608, 3),
        (0x500c10, 3),
    ];
    let expected = floorsweeping(ours_by_hand, 0x0001_0203, 0x0001_0203);
    assert_eq!(steps(&ours())[..], expected);
    // TPCs 2, 1, 3, 0 in this order. Here bits and places are the same.
    let uneven_by_hand = [
        (0x505608, 0),
        (0x500c18, 0),
        (0x504e08, 1),
        (0x500c14, 1),
        (0x505e08, 2),
        (0x500c1c, 2),
        (0x504608, 3),
        (0x500c10, 3),
    ];
    let expected = floorsweeping(uneven_by_hand, 0x0003_0102, 0x0200_0103);
    assert_eq!(steps(&uneven())[..], expected);

    let changed: Vec<_> = steps(&ours())[..4]
        .iter()
        .map(|s| s.value(u32::MAX))
        .collect();
    assert_eq!(
        changed,
        [0xffff_f9ff, 0xffff_f7ff, 0xffff_ffff, 0xffff_dfff]
    );
    let changed: Vec<_> = steps(&ours())[..4].iter().map(|s| s.value(0)).collect();
    assert_eq!(changed, [0x100, 0x1000, 0x800, 0]);
    // Nothing that step 7 may not reach by a list.
    assert!(steps(&ours())
        .iter()
        .all(|s| s.register().is_multiple_of(4)));
}

#[test]
fn only_the_parts_of_our_board_are_known() {
    let good = (3, [0x5, 0xa], PLACES);
    assert!(Parts::known(good.0, good.1, good.2).is_ok());
    for (pes, masks, places) in [
        (1, good.1, good.2),
        (7, good.1, good.2),
        (3, [0xa, 0x5], good.2),
        (3, [0x3, 0xc], good.2),
        (3, [0x7, 0x8], [2, 1, 3, 0]),
        (3, [0x5, 0x2], good.2),
        (3, good.1, [0, 1, 2, 3]),
        (3, good.1, [3, 1, 2, 2]),
    ] {
        assert!(Parts::known(pes, masks, places).is_err());
    }
    assert_eq!(Parts::of([0x5, 0xe], PLACES), None);
    assert_eq!(Parts::of([0x5, 0xa], [3, 3, 2, 0]), None);
    assert_eq!(Parts::of([0x5, 0xa], [4, 1, 2, 0]), None);
    assert_eq!(Parts::of([0x15, 0xa], PLACES), None);
}

/// Sections 4.3 to 4.5 and 4.7 of the plan.
#[test]
fn every_word_that_the_gpu_finds_is_that_of_the_plan() {
    with_context(|context, at, _| {
        let [first, channel] = context.roots();
        let root = |root: u64| [root as u32 | 0xc07, (root >> 32) as u32];
        let spaces = |root: [u32; 2]| {
            let mut all = vec![
                (0x200, root[0]),
                (0x204, root[1]),
                (0x20c, 0xcafe_ca11),
                (0x210, 0x0800_0004),
                (0x298, 1),
                (0x2a0, root[0]),
                (0x2a4, root[1]),
            ];
            all.extend((1..64).map(|space| (0x2a0 + 16 * space, 1)));
            all.retain(|(_, word)| *word != 0);
            all
        };
        assert_eq!(used(at[BLOCK], PAGE), spaces(root(first)));

        let mut instance = vec![
            (0x10, 0xc76f),
            (0x30, 0x102),
            (0x48, 0x0040_0000),
            (0x4c, 0x0009_0000),
            (0x84, 0x2040_0000),
            (0x94, 0x3000_0001),
            (0xac, 0x0003_0000),
            (0xf4, 0x1000),
            (0xf8, 0x8000_0000),
            (0xfc, 0x0001_0000),
            (0x220, 0x0020_0000),
        ];
        instance.extend(spaces(root(channel)));
        instance.sort_unstable();
        assert_eq!(used(at[INSTANCE], PAGE), instance);
        assert_eq!(used(at[USER], PAGE), []);
        assert_eq!(used(at[MARKS], 4 * PAGE), []);

        let runlist = [
            0x8003_0001,
            1,
            1,
            0,
            at[USER] as u32 | 0xf0,
            (at[USER] >> 32) as u32,
            at[INSTANCE] as u32 | 1,
            (at[INSTANCE] >> 32) as u32,
        ];
        let mut runlist: Vec<_> = (0..).step_by(4).zip(runlist).collect();
        runlist.retain(|(_, word)| *word != 0);
        assert_eq!(used(at[RUNLIST], PAGE), runlist);
        let ring = [
            (0, 0x0041_0000),
            (4, 0x2800),
            (8, 0x0041_0100),
            (12, 0x4800),
        ];
        assert_eq!(used(at[RING], PAGE), ring);

        let [one, two] = SEED.numbers();
        let first = [
            0x2001_2017,
            0x0042_0000,
            0x2001_2018,
            0,
            0x2001_2019,
            one,
            0x2001_201a,
            0,
            0x2001_201b,
            1,
        ];
        let second = [
            0x2001_2000,
            0xc7c0,
            0x2002_20a8,
            0,
            0xfe00_0000,
            0x2002_21ec,
            0,
            0xff00_0000,
            0x2001_2087,
            0x1011,
            0x2001_2044,
            0,
            0x2005_2056,
            two,
            0,
            0x0042_0040,
            0,
            8,
        ];
        let words = |start: usize, words: &[u32]| -> Vec<_> {
            let all = (start..).step_by(4).zip(words.iter().copied());
            all.filter(|(_, word)| *word != 0).collect()
        };
        let commands = [words(0, &first), words(0x100, &second)].concat();
        assert_eq!(used(at[COMMANDS], 8 * PAGE), commands);

        let header = [
            (0xc, 0x21),
            (0x14, 0x0801_0000),
            (0x7c, 0x0810_0000),
            (0xa4, 0x0850_0000),
        ];
        assert_eq!(used(at[HEADERS], PAGE), header);
        assert_eq!(used(at[HEADERS + 1], PAGE), header);
        assert_eq!(used(at[IMAGES], 126 * PAGE), [(0x10, 34)]);
        assert_eq!(used(at[IMAGES + 1], 126 * PAGE), []);
    });
}

/// Section 4.1: what lies where, with which rights; and 4.2: which entries of
/// the last directory are in use.
#[test]
fn both_sets_show_what_the_plan_says() {
    lend(|mut region| {
        let parts = ours();
        let start = region.rest().start();
        let built = build(&mut region, wanted(&parts)).unwrap();
        assert_eq!(region.rest().start() - start, 835 * PAGE);
        assert_eq!(835 * PAGE, 0x34_3000);
        let at = addresses(&built);
        let roots = [&built.first, &built.channel].map(|tables| tables.memory().address());
        // Place, pages, the piece in either set, and the low bits of an entry:
        // 0xf means valid, in memory, not cached; 0x20 privileged; 0x40 only
        // to read.
        let both = [
            (0x0800_0000, 1, HEADERS, 1),
            (0x0801_0000, 1, PATCHES, 1),
            (0x0802_0000, 3, BUNDLES, 0),
            (0x0804_0000, 32, POOL, 0),
            (0x0810_0000, 126, IMAGES, 1),
            (0x0820_0000, 256, 15, 0),
            (0x0840_0000, 128, 16, 0),
            (0x0850_0000, 128, ACCESS_MAP, 0),
        ];
        let channel = [
            (0x40_0000, 1, RING, 0x4f),
            (0x41_0000, 8, COMMANDS, 0x4f),
            (0x42_0000, 4, MARKS, 0xf),
        ];
        for (set, root) in roots.into_iter().enumerate() {
            let mut pages = 0;
            let mut check = |place, count, piece: usize, form| {
                for page in 0..count {
                    let found = translate(root, place + page * PAGE);
                    let (memory, entry) = found.unwrap();
                    assert_eq!(memory, at[piece] + page * PAGE, "{place:#x}");
                    assert_eq!(entry & 0xff, form, "{place:#x}");
                }
                assert_eq!(translate(root, place + count * PAGE), None);
                pages += count;
            };
            for (place, count, piece, apart) in both {
                check(place, count, piece + set * apart, 0x2f);
            }
            for (place, count, piece, form) in channel {
                if set == 1 {
                    check(place, count, piece, form);
                } else {
                    assert_eq!(translate(root, place), None);
                }
            }
            assert_eq!(pages, [675, 688][set]);
            let tables = [&built.first, &built.channel][set].memory();
            assert_eq!(tables.length(), [7, 8][set] * PAGE);
            // The last table is in use, so no page too many was taken.
            assert_ne!(used(tables.address() + tables.length() - PAGE, PAGE), []);
        }
        assert!(built.pieces.each().iter().all(|p| !p.is_read_only()));
    });
}

#[test]
fn the_image_must_have_a_size_that_can_be() {
    let parts = ours();
    let with = |image_bytes| Wanted {
        image_bytes,
        ..wanted(&parts)
    };
    lend(|mut region| {
        let start = region.rest().start();
        for bytes in [
            0,
            256,
            0xff00,
            0x7_d501,
            0x7_d580,
            0x10_0100,
            0x20_0000,
            u32::MAX,
        ] {
            assert!(build(&mut region, with(bytes)).is_err(), "{bytes:#x}");
        }
        assert_eq!(region.rest().start(), start, "memory was taken");
    });
    // The largest ends where the attribute buffer begins.
    for bytes in [0x1_0000, 0x7_d500, 0x10_0000] {
        lend(|mut region| {
            let outside = outside(inside(&region));
            let built = build(&mut region, with(bytes)).unwrap();
            CheckedContext::check(built, &parts, outside, no_clean).unwrap();
        });
    }
}

/// One bit of each word in use, in the tables too, and of the first and last
/// word of each piece.
#[test]
fn every_changed_word_is_found_before_the_first_use() {
    with_context(|context, at, outside| {
        let look = || context.look(outside, no_clean);
        assert_eq!(look(), Ok(()));
        for block in [at[BLOCK], at[INSTANCE]] {
            // The one bit that may change later.
            poke(block + 0x210, 0x0800_000c);
            assert!(look().is_err());
            poke(block + 0x210, 0x0800_0004);
        }
        let mut words = Vec::new();
        for piece in [BLOCK, INSTANCE, RUNLIST, RING, HEADERS, HEADERS + 1] {
            words.extend(
                used(at[piece], PAGE)
                    .iter()
                    .map(|(w, _)| at[piece] + *w as u64),
            );
        }
        for patches in [at[PATCHES], at[PATCHES + 1]] {
            words.extend((0..68).map(|word| patches + word * 4));
        }
        words.extend((0..10).map(|word| at[COMMANDS] + word * 4));
        words.extend((0..18).map(|word| at[COMMANDS] + 0x100 + word * 4));
        words.push(at[IMAGES] + 0x10);
        assert!(words.len() > 300, "{}", words.len());
        let pages = [
            1, 1, 1, 1, 1, 8, 4, 1, 1, 1, 1, 126, 126, 3, 32, 256, 128, 128,
        ];
        for (at, pages) in at.iter().zip(pages) {
            words.extend([*at, at + pages * PAGE - 4]);
        }
        for (root, pages) in context.roots().into_iter().zip([7, 8]) {
            let entries = used(root, pages * PAGE);
            words.extend(entries.iter().step_by(9).map(|(w, _)| root + *w as u64));
        }
        for (number, word) in words.into_iter().enumerate() {
            let before = peek(word);
            poke(word, before ^ 1 << (number * 7 % 32));
            assert!(look().is_err(), "{word:#x} of {at:x?}");
            poke(word, before);
        }
        assert_eq!(look(), Ok(()));
    });
}

#[test]
fn each_wrong_way_has_its_name() {
    with_context(|context, at, outside| {
        let with = |changes: &[(u64, u32)]| {
            let before: Vec<_> = changes.iter().map(|(at, _)| (*at, peek(*at))).collect();
            changes.iter().for_each(|(at, word)| poke(*at, *word));
            let found = context.look(outside, no_clean);
            before.iter().for_each(|(at, word)| poke(*at, *word));
            found.unwrap_err()
        };
        let patches = at[PATCHES];
        // A pair too many.
        assert_eq!(
            with(&[(patches + 272, 0x4181dc)]),
            Wrong::Byte("first patches", 272)
        );
        assert_eq!(
            with(&[(patches, 0x40_8010)]),
            Wrong::Pair(1, "another register")
        );
        // The register and the image would differ.
        assert_eq!(
            with(&[(patches + 4, 0x0008_0410)]),
            Wrong::Pair(1, "not the same for the register as for the image")
        );
        // The channel's root in the first block, and the other way round.
        let [first, channel] = context.roots();
        assert_eq!(
            with(&[(at[BLOCK] + 0x200, channel as u32 | 0xc07)]),
            Wrong::Byte(
                "first instance block",
                0x201 + usize::from(first as u32 >> 8 & 0xff == channel as u32 >> 8 & 0xff)
            )
        );
        assert_eq!(
            with(&[(at[HEADERS] + 0x7c, 0x0810_1000)]),
            Wrong::Byte("first header", 0x7d)
        );
        let command = |at_: u64, word| with(&[(at[COMMANDS] + at_, word)]);
        assert_eq!(
            command(0, 0x2001_0017),
            Wrong::Command("another subchannel", 0)
        );
        assert_eq!(
            command(0x100, 0x2001_2001),
            Wrong::Command("a method that does not belong there", 0x104)
        );
        // The second mark in what only the engine may see.
        assert_eq!(
            command(0x13c, 0x0802_0000),
            Wrong::Command("another value", 0x13c)
        );
        assert_eq!(
            command(0x130, 0x2006_2056),
            Wrong::Command("a command that is cut off", 0x130)
        );
        // Again: a table that was used before.
        let before = [channel];
        let other = Outside {
            before: &before,
            ..outside
        };
        assert_eq!(context.look(other, no_clean), Err(Wrong::SameTables));
        let small = Outside {
            inside: (outside.inside.0 + PAGE, outside.inside.1),
            ..outside
        };
        assert!(matches!(
            context.look(small, no_clean),
            Err(Wrong::Place(..))
        ));
    });
}

/// Mistakes that a changed bit does not make.
#[test]
fn pieces_and_tables_that_are_exchanged_are_refused() {
    let wrong = |change: &dyn Fn(&mut Built)| {
        lend(|mut region| {
            let outside = outside(inside(&region));
            let parts = ours();
            let mut built = build(&mut region, wanted(&parts)).unwrap();
            change(&mut built);
            CheckedContext::check(built, &parts, outside, no_clean).unwrap_err()
        })
    };
    // Each header would lead to the other's image.
    for exchange in [
        (|b: &mut Built| b.pieces.headers.reverse()) as fn(&mut Built),
        |b| b.pieces.patches.reverse(),
        |b| b.pieces.images.reverse(),
        |b| core::mem::swap(&mut b.first, &mut b.channel),
        |b| core::mem::swap(&mut b.pieces.pool, &mut b.pieces.targets),
        |b| core::mem::swap(&mut b.pieces.block, &mut b.pieces.marks),
    ] {
        assert!(matches!(
            wrong(&exchange),
            Wrong::Shown(_) | Wrong::Byte(..)
        ));
    }
    let twice = |built: &mut Built| built.numbers = [7, 7];
    assert!(matches!(wrong(&twice), Wrong::Command(..)));
    // More in the channel's tables than anybody knows of.
    lend(|mut region| {
        let outside = outside(inside(&region));
        let parts = ours();
        let wanted = Wanted {
            more_pages: 1,
            ..wanted(&parts)
        };
        let mut built = build(&mut region, wanted).unwrap();
        let extra = region.take(PAGE, PAGE).unwrap();
        let place = 0x1000_0000;
        built.channel.map(&extra, place, Rights::READ).unwrap();
        let found = CheckedContext::check(built, &parts, outside, no_clean);
        assert_eq!(found.unwrap_err(), Wrong::Shown(place));
    });
}

/// A buffer's value one page or block further on, in the registers as well.
#[test]
fn an_address_beside_its_buffer_is_refused() {
    lend(|mut region| {
        let outside = outside(inside(&region));
        let parts = ours();
        // The tables show the pool one page further on than the patches say,
        // and the reader finds that by the tables.
        let mut built = build(&mut region, wanted(&parts)).unwrap();
        let mut tables = Tables::new(region.take(7 * PAGE, PAGE).unwrap());
        for mapping in built.first.mappings() {
            let place = mapping.place();
            let pieces = built.pieces.each();
            let piece = pieces.iter().find(|p| p.address() == mapping.address());
            let further = if place == 0x0804_0000 { PAGE } else { 0 };
            tables
                .map(piece.unwrap(), place + further, mapping.rights())
                .unwrap();
        }
        built.first = tables;
        let found = CheckedContext::check(built, &parts, outside, no_clean);
        assert!(matches!(found, Err(Wrong::Shown(_))));
    });
}

#[test]
fn an_image_counts_only_with_all_marks_of_fecs() {
    with_context(|context, at, _| {
        let image = at[IMAGES];
        let saved = save(context).unwrap();
        assert_eq!(saved.beyond, None);
        assert_eq!((peek(image + 0x1c), peek(image + 0x10)), (1, 34));
    });
    for (missing, _) in marks() {
        with_context(|mut context, at, _| {
            let fecs = Fecs::bind(context.block());
            context.prepare_save(no_clean).unwrap();
            fecs.save(IMAGE_BYTES);
            poke(at[IMAGES] + missing as u64, 0);
            assert_eq!(
                context.saved(no_clean).unwrap_err(),
                Wrong::NotSaved(missing)
            );
        });
    }
    with_context(|mut context, at, _| {
        // FECS may have written before; that is told, and not judged.
        poke(at[IMAGES] + 0x40, 5);
        poke(at[IMAGES] + 0x1fc, 0xface_b00c);
        let before = context.prepare_save(no_clean).unwrap();
        let expected = BeforeSave {
            changed: 2,
            marks: 1,
        };
        assert_eq!(before, expected);
        let words = [0x1c, 0x20, 0x60].map(|word| peek(at[IMAGES] + word));
        assert_eq!(words, [1, 0, 0]);
        for (mark, word) in marks() {
            poke(at[IMAGES] + mark as u64, word);
        }
        assert_eq!(context.saved(no_clean).unwrap_err(), Wrong::Empty);
    });
    with_context(|mut context, at, _| {
        context.prepare_save(no_clean).unwrap();
        Fecs::bind(at[BLOCK]).save(IMAGE_BYTES);
        poke(at[PATCHES] + 4, 0);
        assert!(matches!(context.saved(no_clean), Err(Wrong::Pair(1, _))));
    });
    with_context(|mut context, at, outside| {
        context.prepare_save(no_clean).unwrap();
        Fecs::bind(at[BLOCK]).save(IMAGE_BYTES + 8);
        let saved = context.saved(no_clean).unwrap();
        assert_eq!(saved.beyond, Some(0x7_d500));
        // Not copied, since no channel has a use for it.
        assert!(saved.copy(outside, no_clean).is_ok());
    });
}

/// Section 4.5: the bytes in which the channel's image is another one.
fn changed_words() -> Vec<(u64, u32, u32)> {
    [
        (0x10, 0, 34),
        (0x14, 0, 0x0801_0000),
        (0x18, 0, 0),
        (0x28, 0xffff_fff8, 0),
        (0x2c, 0, 0),
        (0x3c, 0xffff_fff7, 0),
        (0x94, 0, 0),
        (0xa0, 0, 2),
        (0xa4, 0, 0x0850_0000),
        (0xa8, 0, 0),
        (0xd0, 0, 0),
        (0xd4, 0, 0),
        (0xd8, 0, 0),
        (0xdc, 0, 0),
        (0xf4, 0, 0),
        (0xf8, 0, 0),
    ]
    .into()
}

#[test]
fn the_copy_differs_only_where_it_must() {
    with_channel(|channel, at, outside| {
        let [from, to] = [at[IMAGES], at[IMAGES + 1]];
        let changes = changed_words();
        for word in (0..126 * PAGE).step_by(4) {
            let mut wanted = peek(from + word);
            if let Some((_, keep, set)) = changes.iter().find(|(at, ..)| *at == word) {
                wanted = wanted & keep | set;
            }
            assert_eq!(peek(to + word), wanted, "{word:#x}");
        }
        let look = || channel.look_before_submit(outside, no_clean);
        assert_eq!(look(), Ok(()));
        // Each change forgotten. Two words were the same before: the number of
        // patches and the upper half of their address.
        let mut different = 0;
        for (at, ..) in &changes {
            let (old, new) = (peek(from + at), peek(to + at));
            if old != new {
                different += 1;
                poke(to + at, old);
                assert_eq!(
                    look().map_err(|wrong| match wrong {
                        Wrong::Byte("image", byte) => byte as u64 / 4 * 4,
                        other => panic!("{other}"),
                    }),
                    Err(*at)
                );
                poke(to + at, new);
            }
        }
        assert!(different == 14, "{different}");
        // And any other word of the copy.
        for word in [0, 0x84, 0xfc, 0x2fc, 0x300, 0x5_0000, 0x7_d4fc, 0x7_d500] {
            let before = peek(to + word);
            poke(to + word, before ^ 0x100);
            assert!(look().is_err(), "{word:#x}");
            poke(to + word, before);
        }
        assert_eq!(look(), Ok(()));
    });
}

#[test]
fn strays_after_the_copy_are_found() {
    with_channel(|mut channel, at, outside| {
        assert_eq!(channel.runlist(), at[RUNLIST]);
        channel.fill_ring_up_to(2).unwrap();
        let line = channel.shared_line().unwrap();
        assert_eq!(peek(at[USER] + 0x8c), 2);
        assert_eq!((line.start(), line.length()), (at[USER] + 0x80, 64));
        let [one, two] = SEED.numbers();
        for (which, number) in [(0, one), (1, two)] {
            let line = channel.mark_line(which).unwrap();
            assert_eq!(channel.number(which), Some(number));
            assert_eq!(channel.mark(which), Some(0));
            assert_eq!(line.start(), at[MARKS] + 64 * which as u64);
            poke(line.start(), number);
            assert_eq!(channel.mark(which), Some(number));
        }
        assert_eq!(channel.number(2), None);
        // What is theirs to write: their part of both instance blocks, the
        // channel's own page, both headers, the channel's image, the buffers.
        for free in [
            at[BLOCK] + 0x1fc,
            at[INSTANCE] + 0x10,
            at[USER] + 0x88,
            at[HEADERS] + 0x20,
            at[HEADERS + 1] + 0xf0,
            at[IMAGES + 1] + 0xf8,
            at[BUNDLES],
            at[POOL] + 4,
        ] {
            poke(free, 0x55);
        }
        let look = |launches| channel.look_again(launches, outside, no_clean);
        assert_eq!(look(0), Ok(()));
        // The kind of the saved state is the chip's to say, in both blocks.
        assert_eq!(channel.kinds_set(), [false; 2]);
        for (number, piece) in [BLOCK, INSTANCE].into_iter().enumerate() {
            poke(at[piece] + 0x210, 0x0800_000c);
            assert_eq!(channel.kinds_set()[number], true);
            assert_eq!(look(0), Ok(()));
            // Before the submit nobody but FECS has had a block.
            let before = channel.look_before_submit(outside, no_clean);
            assert!(before.is_err());
            for bit in (0..32).filter(|bit| *bit != 3) {
                poke(at[piece] + 0x210, 0x0800_000c ^ 1 << bit);
                assert!(look(0).is_err(), "bit {bit}");
            }
            poke(at[piece] + 0x210, 0x0800_0004);
            // It may come at any moment, also between two reads.
            for next in [0x0800_000c, 0x0800_0004] {
                let now = peek(at[piece] + 0x210);
                assert_ne!(now, next);
                let above = u64::from(peek(at[piece] + 0x214)) << 32;
                written_after_a_read(at[piece] as usize + 0x210, above | u64::from(next));
                assert_eq!(look(0), Ok(()));
                assert_eq!(peek(at[piece] + 0x210), next);
            }
        }
        for fixed in [
            at[BLOCK] + 0x200,
            at[INSTANCE] + 0x210,
            at[USER] + 0x200,
            at[RUNLIST] + 0x10,
            at[RING] + 0x10,
            at[COMMANDS] + 0x3fc,
            at[COMMANDS] + 0x400,
            at[MARKS] + 4,
            at[MARKS] + 0x44,
            at[MARKS] + 0x80,
            at[PATCHES] + 12,
            at[PATCHES + 1] + 12,
            at[IMAGES] + 0x300,
            at[IMAGES] + 0x4_0000,
            at[IMAGES] + 126 * PAGE - 4,
            at[ACCESS_MAP] + 0x4_0000,
            channel.root() + 8,
        ] {
            let before = peek(fixed);
            poke(fixed, before ^ 0x10);
            assert!(look(0).is_err(), "{fixed:#x} of {at:x?}");
            poke(fixed, before);
        }
        // One launch of step 8 has a ring entry, commands and a mark.
        for used in [at[RING] + 0x10, at[COMMANDS] + 0x47c, at[MARKS] + 0x80] {
            poke(used, 1);
        }
        assert!(look(0).is_err());
        assert_eq!(look(1), Ok(()));
        poke(at[COMMANDS] + 0x480, 1);
        assert!(look(1).is_err());
    });
}

/// Does what step 8 will do with a board.
struct NoBoard {
    seen: Vec<u64>,
}

impl Hands for NoBoard {
    type Failure = ();
    fn wait_for(&mut self, mark: Ours, _: u32) -> Result<(), ()> {
        self.seen.push(mark.start());
        Ok(())
    }
    fn flush(&mut self, _: Register) -> Result<(), ()> {
        Ok(())
    }
    fn invalidate(&mut self, _: Ours) {}
}

/// Steps 7 and 8 together: the launch finds its places in this channel.
#[test]
fn a_launch_fits_into_the_channel() {
    lend(|mut region| {
        let inside = inside(&region);
        let parts = ours();
        let wanted = Wanted {
            more_pages: 1,
            ..wanted(&parts)
        };
        let start = region.rest().start();
        let mut built = build(&mut region, wanted).unwrap();
        let at = addresses(&built);
        let inputs = region.take(32 * PAGE, PAGE).unwrap();
        let results = region.take(64 * PAGE, PAGE).unwrap();
        // Code, banks and descriptors of step 8 come last, one after the other.
        let start_of_code = region.rest().start();
        let pieces = launch::Pieces::take(&mut region).unwrap();
        // The copies for the CPU are 48 more than in the plan.
        let copies = (248u64 * 768).div_ceil(PAGE);
        let taken = (region.rest().start() - start) / PAGE;
        assert_eq!(taken - copies, 998);
        pieces.map(&mut built.channel).unwrap();
        let rights = [Rights::READ, Rights::READ_WRITE];
        for ((piece, place), rights) in [(&inputs, 0x1006_0000), (&results, 0x1009_0000)]
            .into_iter()
            .zip(rights)
        {
            built.channel.map(piece, place, rights).unwrap();
        }
        let mapped: u64 = built.channel.mappings().iter().map(|m| m.length()).sum();
        assert_eq!(mapped / PAGE, 850);

        let [code, banks, descriptors] = pieces.shown();
        assert_eq!(code.0.start(), start_of_code);
        let data = [
            (inputs.memory(), 0x1006_0000, false),
            (results.memory(), 0x1009_0000, true),
        ];
        let work = [code, banks, descriptors, data[0], data[1]];
        let work = work.map(|(memory, place, write)| Work {
            memory,
            place,
            write,
        });
        let outside = Outside {
            inside,
            before: &[],
            work: &work,
        };
        let context = CheckedContext::check(built, &parts, outside, no_clean).unwrap();
        let mut channel = save(context).unwrap().copy(outside, no_clean).unwrap();

        let image = invented(&usual());
        let data = [&inputs, &results];
        let loaded = pieces.load(&image, &["vector_add"], SEED).unwrap();
        let around = channel.around(&data);
        let idle = Idle::check(loaded, around.tables, no_clean).unwrap();
        let arguments = [
            (0x1006_4000, false),
            (0x1006_8000, false),
            (0x1009_1000, true),
        ]
        .map(|(place, output)| {
            let bytes = 4096;
            if output {
                Argument::Output { place, bytes }
            } else {
                Argument::Input { place, bytes }
            }
        });
        let arguments = [&arguments[..], &[Argument::Number(1024)]].concat();
        let asked = Asked {
            program: idle.program("vector_add").unwrap(),
            blocks: [4, 1, 1],
            threads: [256, 1, 1],
            arguments: &arguments,
            number: 0x1234,
        };
        let launch = idle.prepare(&asked, around, no_clean).unwrap();
        assert_eq!(launch.entries(), 3);
        let mut board = NoBoard { seen: Vec::new() };
        let idle = finish(&mut board, launch).unwrap().into_idle();
        assert_eq!(board.seen, [at[MARKS] + 0x80]);
        assert_eq!(idle.count(), 1);
        assert_eq!(channel.look_again(1, outside, no_clean), Ok(()));
        assert!(channel.look_again(0, outside, no_clean).is_err());
        let outside = Outside {
            work: &[],
            ..outside
        };
        assert!(matches!(
            channel.look_again(1, outside, no_clean),
            Err(Wrong::Shown(0x1000_0000))
        ));
    });
}

/// The places of the compute class's windows, which are not in the tables.
#[test]
fn no_page_covers_the_windows() {
    lend(|mut region| {
        let mut tables = Tables::new(region.take(16 * PAGE, PAGE).unwrap());
        let mut map = |place: u64, pages: u64| {
            let piece = region.take(pages * PAGE, PAGE).unwrap();
            tables.map(&piece, place, Rights::READ)
        };
        assert!(map(0xfdff_f000, 1).is_ok());
        for (place, pages) in [
            (0xfe00_0000, 1),
            (0xfdff_e000, 3),
            (0xff00_0000, 1),
            (0xffff_f000, 1),
        ] {
            assert!(map(place, pages).is_err(), "{place:#x}");
        }
        assert!(map(0x1_0000_0000, 1).is_ok());
    });
}

/// The window with weights: high memory, from 1 GiB on for the GPU, and only to
/// be read. Everything else is refused before FECS or the host knows the
/// tables.
#[test]
fn the_window_is_high_read_only_and_in_its_place() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Slip {
        None,
        /// The GPU's address, for the tables and for what is said of them.
        Place(u64),
        /// Memory of the region.
        Low,
        /// They say other things than the tables show.
        SaysWritable,
        SaysPlace(u64),
        SaysLonger,
        SaysNothing,
    }
    const START: u64 = 0x4000_0000;
    const BYTES: u64 = 3 << 20;
    const END: u64 = 0x6a30_0000;
    let shown = |place| Err(Wrong::Shown(place));
    for (slip, verdict) in [
        (Slip::None, Ok(())),
        (Slip::Place(END - BYTES), Ok(())),
        (Slip::Place(END - BYTES + PAGE), shown(END - BYTES + PAGE)),
        (Slip::Place(END), shown(END)),
        (Slip::Place(START - PAGE), shown(START - PAGE)),
        (Slip::Place(0x2000_0000), shown(0x2000_0000)),
        (Slip::Low, shown(START)),
        (Slip::SaysWritable, shown(START)),
        (Slip::SaysPlace(START + PAGE), shown(START)),
        (Slip::SaysLonger, shown(START)),
        (Slip::SaysNothing, shown(START)),
    ] {
        lend(|mut region| {
            let parts = ours();
            let more = Wanted {
                more_pages: 6,
                ..wanted(&parts)
            };
            let mut built = build(&mut region, more).unwrap();
            let mut high = window(BYTES);
            let (start, end) = high.span();
            let weights = match slip {
                Slip::Low => region.take(BYTES, PAGE).unwrap(),
                _ => high.take_weights().unwrap(),
            };
            let place = match slip {
                Slip::Place(place) => place,
                _ => START,
            };
            built.channel.map(&weights, place, Rights::READ).unwrap();
            let longer = memory_at(weights.address(), BYTES + PAGE);
            let work = [Work {
                memory: if slip == Slip::SaysLonger {
                    longer
                } else {
                    weights.memory()
                },
                place: match slip {
                    Slip::SaysPlace(other) => other,
                    _ => place,
                },
                write: slip == Slip::SaysWritable,
            }];
            let outside = Outside {
                inside: inside(&region),
                before: &[],
                work: if slip == Slip::SaysNothing {
                    &[]
                } else {
                    &work
                },
            };
            let checked = CheckedContext::check(built, &parts, outside, no_clean);
            assert_eq!(checked.map(drop), verdict, "{slip:?}");
            unmap(start, end - start);
        });
    }
}
