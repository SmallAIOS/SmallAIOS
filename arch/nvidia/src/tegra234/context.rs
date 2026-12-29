// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Writes all memory of step 7: for the graphics engine's first context, which
//! FECS makes in address space of its own, and for the channel that then gets a
//! copy of it.
//!
//! **Two sets of page tables, the same addresses.** Header, patches and image
//! exist twice, the engine's own buffers once. The channel can never reach the
//! first image, and an address in a register or in the image means the same in
//! both.
//!
//! **Found by their addresses in memory,** past every page table: both instance
//! blocks, the channel's own page (USERD) and the runlist.
//!
//! This file only writes. Whether the result is right says `context_walk.rs`,
//! and only its types give out addresses.

use super::buffers::{Pairs, PAIRS};
use super::channel::Contents;
use super::floorsweep::Parts;
use super::instance::{fill_instance, put, put_long};
use super::launch_commands;
use super::page_tables::{Rights, Tables};
use super::region::{Piece, Region, View, PAGE};
use super::regs;

/// The memory without page tables. What is there twice is there first for the
/// first context, then for the channel.
#[derive(Debug)]
pub(super) struct Pieces {
    /// Instance block of the first context.
    pub block: Piece,
    /// That of the channel, its own page, its runlist, and what it reads and
    /// writes.
    pub instance: Piece,
    pub user: Piece,
    pub runlist: Piece,
    pub ring: Piece,
    pub commands: Piece,
    pub marks: Piece,
    pub headers: [Piece; 2],
    pub patches: [Piece; 2],
    pub images: [Piece; 2],
    /// The engine's own.
    pub bundles: Piece,
    pub pool: Piece,
    pub attributes: Piece,
    pub targets: Piece,
    pub access_map: Piece,
}

pub(super) const NAMES: [&str; 18] = [
    "first instance block",
    "instance block",
    "own page",
    "runlist",
    "ring",
    "commands",
    "marks",
    "first header",
    "header",
    "first patches",
    "patches",
    "first image",
    "image",
    "bundle buffer",
    "page pool",
    "attribute buffer",
    "buffer for render targets",
    "access map",
];

impl Pieces {
    fn take(region: &mut Region, image: u64) -> Option<Self> {
        let mut take = |pages| region.take(pages * PAGE, PAGE);
        Some(Self {
            block: take(1)?,
            instance: take(1)?,
            user: take(1)?,
            runlist: take(1)?,
            ring: take(1)?,
            commands: take(regs::GRAPHICS_COMMANDS_PAGES)?,
            marks: take(regs::GRAPHICS_MARKS_PAGES)?,
            headers: [take(1)?, take(1)?],
            patches: [take(1)?, take(1)?],
            images: [take(image)?, take(image)?],
            bundles: take(regs::BUNDLES_PAGES)?,
            pool: take(regs::POOL_PAGES)?,
            attributes: take(regs::ATTRIBUTES_PAGES)?,
            targets: take(regs::TARGETS_PAGES)?,
            access_map: take(regs::ACCESS_MAP_PAGES)?,
        })
    }

    /// In the order of [`NAMES`].
    pub const fn each(&self) -> [&Piece; NAMES.len()] {
        let [first_header, header] = &self.headers;
        let [first_patches, patches] = &self.patches;
        let [first_image, image] = &self.images;
        [
            &self.block,
            &self.instance,
            &self.user,
            &self.runlist,
            &self.ring,
            &self.commands,
            &self.marks,
            first_header,
            header,
            first_patches,
            patches,
            first_image,
            image,
            &self.bundles,
            &self.pool,
            &self.attributes,
            &self.targets,
            &self.access_map,
        ]
    }

    /// What both sets show. `which` is 0 for the first context.
    fn map_context(&self, which: usize, tables: &mut Tables) -> Result<(), &'static str> {
        let own = [&self.headers, &self.patches, &self.images].map(|both| both.get(which));
        let [Some(header), Some(patches), Some(image)] = own else {
            return Err("there are two contexts");
        };
        // A kernel gone wrong must not reach any of it.
        let rights = Rights {
            privileged: true,
            ..Rights::READ_WRITE
        };
        for (piece, place) in [
            (header, regs::HEADER_PLACE),
            (patches, regs::PATCHES_PLACE),
            (&self.bundles, regs::BUNDLES_PLACE),
            (&self.pool, regs::POOL_PLACE),
            (image, regs::CONTEXT_IMAGE_PLACE),
            (&self.attributes, regs::ATTRIBUTES_PLACE),
            (&self.targets, regs::TARGETS_PLACE),
            (&self.access_map, regs::ACCESS_MAP_PLACE),
        ] {
            tables.map(piece, place, rights)?;
        }
        Ok(())
    }
}

/// What the memory depends on.
#[derive(Debug, Clone, Copy)]
pub(super) struct Wanted<'a> {
    /// What FECS said in step 5.
    pub image_bytes: u32,
    pub parts: &'a Parts,
    /// For the numbers of the two marks. Another one than in step 6.
    pub contents: Contents,
    /// Whether step 8 will add its memory to the channel's tables.
    pub launches: bool,
}

/// Memory that was filled, and nobody has checked.
#[derive(Debug)]
pub(super) struct Built {
    pub pieces: Pieces,
    pub first: Tables,
    /// Step 8 may add its memory here, before the check: no table changes
    /// afterwards.
    pub channel: Tables,
    pub pairs: Pairs,
    pub image_bytes: usize,
    pub numbers: [u32; 2],
}

/// Take the memory and fill it. The image that FECS will save is left empty.
pub(super) fn build(region: &mut Region, wanted: Wanted<'_>) -> Result<Built, &'static str> {
    const NONE: &str = "there is no memory left";
    let bytes = wanted.image_bytes;
    if !bytes.is_multiple_of(regs::IMAGE_SIZE_UNIT)
        || !(regs::IMAGE_SIZE_LEAST..=regs::CONTEXT_IMAGE_MOST).contains(&bytes)
    {
        return Err("a context image of a size that cannot be");
    }
    let mut tables = |pages| {
        let memory = region.take(pages * PAGE, PAGE).ok_or(NONE)?;
        Ok::<_, &str>((memory.address(), Tables::new(memory)))
    };
    let (first_root, mut first) = tables(regs::PRIVATE_TABLE_PAGES)?;
    let pages = regs::GRAPHICS_TABLE_PAGES + u64::from(wanted.launches);
    let (root, mut channel) = tables(pages)?;
    let mut pieces = Pieces::take(region, u64::from(bytes).div_ceil(PAGE)).ok_or(NONE)?;

    channel.map(&pieces.ring, regs::RING_PLACE, Rights::READ)?;
    channel.map(&pieces.commands, regs::COMMANDS_PLACE, Rights::READ)?;
    channel.map(&pieces.marks, regs::MARKS_PLACE, Rights::READ_WRITE)?;
    pieces.map_context(0, &mut first)?;
    pieces.map_context(1, &mut channel)?;

    for (block, root) in [
        (&mut pieces.block, first_root),
        (&mut pieces.instance, root),
    ] {
        fill_instance(block, root);
        let header = regs::HEADER_PLACE | u64::from(regs::INSTANCE_CONTEXT_FORM);
        put_long(block, regs::INSTANCE_CONTEXT_AT, header);
    }
    fill_host_part(&mut pieces.instance);
    fill_runlist(&mut pieces);
    pieces.headers.iter_mut().for_each(fill_header);

    let shared = [
        &pieces.bundles,
        &pieces.pool,
        &pieces.attributes,
        &pieces.targets,
    ];
    let pairs = Pairs::new(&first, wanted.parts, shared)?;
    for patches in &mut pieces.patches {
        for (at, (register, value)) in (0..).step_by(8).zip(pairs.iter()) {
            put(patches, at, register);
            put(patches, at + 4, value);
        }
    }
    let [image, _] = &mut pieces.images;
    put(image, regs::PATCH_COUNT_AT, PAIRS as u32);

    let numbers = wanted.contents.numbers();
    fill_ring(&mut pieces, numbers);
    Ok(Built {
        pieces,
        first,
        channel,
        pairs,
        image_bytes: bytes as usize,
        numbers,
    })
}

/// The header leads to the image, to the patches and to the access map.
fn fill_header(header: &mut Piece) {
    let image = regs::CONTEXT_IMAGE_PLACE;
    put(header, regs::HEADER_KIND_AT, regs::HEADER_KIND);
    // Only here the upper half comes first.
    put(header, regs::IMAGE_HIGH_AT, (image >> 32) as u32);
    put(header, regs::IMAGE_LOW_AT, image as u32);
    put_long(header, regs::PATCH_PLACE_AT, regs::PATCHES_PLACE);
    put_long(header, regs::MAP_PLACE_AT, regs::ACCESS_MAP_PLACE);
}

fn fill_ring(pieces: &mut Pieces, [first, second]: [u32; 2]) {
    let mark = regs::MARKS_PLACE + regs::MARK_B_AT as u64;
    let first = launch_commands::first(regs::MARKS_PLACE, first);
    let second = launch_commands::second(mark, second);
    let lists: [(usize, &[u32]); 2] = [(0, &first), (regs::COMMANDS_B_AT, &second)];
    for (entry, (at, words)) in lists.into_iter().enumerate() {
        for (at, word) in (at..).step_by(4).zip(words) {
            put(&mut pieces.commands, at, *word);
        }
        // Far below 4 GiB, so the upper half has only the length.
        let place = regs::COMMANDS_PLACE + at as u64;
        let words = (words.len() as u64) << (32 + regs::RING_WORDS_SHIFT);
        put_long(&mut pieces.ring, entry * 8, place | words);
    }
}

// The next two are the same in `channel.rs`, whose own are private. They
// belong in one place.

/// The part of the instance block in which the host finds the ring. The
/// channel is not privileged. Its method buffer is that of step 6.
fn fill_host_part(block: &mut Piece) {
    let ring = regs::RING_PLACE;
    let size = regs::RING_ENTRIES_LOG2 << regs::HOST_RING_SIZE_SHIFT;
    let channel = regs::CHANNEL_NUMBER << regs::HOST_CHANNEL_SHIFT;
    for (at, word) in [
        (regs::HOST_SIGNATURE_AT, regs::HOST_SIGNATURE),
        (regs::HOST_ACQUIRE_AT, regs::HOST_ACQUIRE),
        (regs::HOST_RING_AT, ring as u32),
        (regs::HOST_RING_AT + 4, (ring >> 32) as u32 | size),
        (regs::HOST_HEADER_AT, regs::HOST_HEADER),
        (regs::HOST_DEVICE_AT, regs::HOST_DEVICE),
        (regs::HOST_TARGET_AT, regs::CONTEXTS_VALID),
        (regs::HOST_CONFIG_AT, regs::HOST_CONFIG),
        (regs::HOST_EVENTS_AT, regs::HOST_EVENTS),
        (regs::HOST_CHANNEL_AT, channel),
    ] {
        put(block, at, word);
    }
    put_long(block, regs::METHOD_BUFFER_AT, regs::METHOD_BUFFER_PLACE);
}

/// A group with one channel. Each runlist has a table of channels of its own,
/// so this one is number 1 as well.
fn fill_runlist(pieces: &mut Pieces) {
    let (user, instance) = (pieces.user.address(), pieces.instance.address());
    let entries = [
        regs::RUNLIST_GROUP,
        1,
        regs::CHANNEL_NUMBER,
        0,
        user as u32 | regs::RUNLIST_USERD_FORM,
        (user >> 32) as u32,
        instance as u32 | regs::RUNLIST_CHANNEL_FORM,
        (instance >> 32) as u32,
    ];
    for (at, word) in (0..).step_by(4).zip(entries) {
        put(&mut pieces.runlist, at, word);
    }
}

/// The last words before FECS saves: this context has no depth buffer. FECS
/// has known the image since the bind, so this writes three words and leaves
/// the others.
pub(super) fn forget_depth(image: &mut Piece) {
    for (at, word) in [
        (regs::DEPTH_AT, regs::DEPTH_NOT_KEPT),
        (regs::DEPTH_LOW_AT, 0),
        (regs::DEPTH_HIGH_AT, 0),
    ] {
        put(image, at, word);
    }
}

/// What the copy of an image gets for its channel: where, which bits are
/// cleared, and which are set.
type Change = (usize, u32, u32);

fn changes() -> [Change; 16] {
    let whole = |at, word| (at, u32::MAX, word);
    let halves = |place: u64| [place as u32, (place >> 32) as u32];
    let [patches, patches_high] = halves(regs::PATCHES_PLACE);
    let [map, map_high] = halves(regs::ACCESS_MAP_PLACE);
    [
        whole(regs::SAVES_IDLE_AT, 0),
        whole(regs::SAVES_BLOCK_AT, 0),
        whole(regs::SAVES_GRAPHICS_AT, 0),
        whole(regs::SAVES_INSTRUCTION_AT, 0),
        whole(regs::SAVES_AT, 0),
        whole(regs::LOADS_AT, 0),
        whole(regs::MAP_USE_AT, regs::MAP_USE),
        whole(regs::MAP_PLACE_AT, map),
        whole(regs::MAP_PLACE_AT + 4, map_high),
        (regs::OPTIONS_AT, regs::OPTION_VERIFY, 0),
        whole(regs::PATCH_COUNT_AT, PAIRS as u32),
        whole(regs::PATCH_PLACE_AT, patches),
        whole(regs::PATCH_PLACE_AT + 4, patches_high),
        (regs::COUNTERS_AT, regs::COUNTERS_MASK, 0),
        whole(regs::COUNTERS_LOW_AT, 0),
        whole(regs::COUNTERS_HIGH_AT, 0),
    ]
}

/// Copy a saved image, `bytes` of it, and change what must be another one for
/// the channel. None if one of them is too short.
pub(super) fn copy_image(from: View<'_>, to: &mut Piece, bytes: usize) -> Option<()> {
    let target = to.bytes().get_mut(..bytes)?;
    for (at, target) in (0..).step_by(8).zip(target.chunks_exact_mut(8)) {
        target.copy_from_slice(&from.long(at)?.to_le_bytes());
    }
    for (at, clear, set) in changes() {
        put(to, at, from.word(at)? & !clear | set);
    }
    Some(())
}
