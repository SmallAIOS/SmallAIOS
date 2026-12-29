// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Writes all memory that the PMU's program gets, for step 5: what it is told
//! at its start, an instance block with page tables, and the memory in which
//! we talk to it.
//!
//! The program reads the first page, writes a dump of itself if it crashes,
//! and reads the instance block by their addresses in memory. The surface with
//! the queues and the trace it sees only through the page tables.
//!
//! This file only writes. Whether the result is right says `pmu_walk.rs`, and
//! only its [`super::pmu_walk::WalkedPmu`] gives out the addresses.

use super::page_tables::{Rights, Tables};
use super::region::{Piece, Region, PAGE};
use super::regs;

/// The memory of the PMU's program without its page tables.
#[derive(Debug)]
pub(super) struct Pieces {
    pub told: Piece,
    pub dump: Piece,
    pub surface: Piece,
    pub trace: Piece,
    pub instance: Piece,
}

impl Pieces {
    fn take(region: &mut Region) -> Option<Self> {
        let mut take = |bytes| region.take(bytes, PAGE);
        Some(Self {
            told: take(PAGE)?,
            dump: take(u64::from(regs::PMU_DUMP_BYTES))?,
            surface: take(u64::from(regs::PMU_SURFACE_BYTES))?,
            trace: take(u64::from(regs::PMU_TRACE_BYTES))?,
            instance: take(PAGE)?,
        })
    }

    pub fn each(&self) -> [&Piece; 5] {
        [
            &self.told,
            &self.dump,
            &self.surface,
            &self.trace,
            &self.instance,
        ]
    }
}

fn put(piece: &mut Piece, at: usize, word: u32) {
    piece.bytes()[at..][..4].copy_from_slice(&word.to_le_bytes());
}

/// The lower half first.
fn put_long(piece: &mut Piece, at: usize, long: u64) {
    piece.bytes()[at..][..8].copy_from_slice(&long.to_le_bytes());
}

/// Take the memory and fill it. It is all zeros before.
pub(super) fn build(region: &mut Region) -> Result<(Pieces, Tables), &'static str> {
    const NONE: &str = "there is no memory left";
    let mut pieces = Pieces::take(region).ok_or(NONE)?;
    let tables = region.take(regs::PMU_TABLE_PAGES * PAGE, PAGE);
    let root = tables.as_ref().map(Piece::address).ok_or(NONE)?;
    let mut tables = Tables::new(tables.ok_or(NONE)?);
    let (surface, trace) = (regs::PMU_SURFACE_PLACE, regs::PMU_TRACE_PLACE);
    tables.map(&pieces.surface, surface, Rights::READ_WRITE)?;
    tables.map(&pieces.trace, trace, Rights::READ_WRITE)?;

    fill_instance(&mut pieces.instance, root);
    // The program finds itself told where the surface is there, too.
    put_long(&mut pieces.surface, regs::SURFACE_SELF_AT, surface);

    let through_tables = |bytes| bytes | regs::TOLD_THROUGH_TABLES;
    let (dump, instance) = (pieces.dump.address(), pieces.instance.address());
    let told = &mut pieces.told;
    put(told, 0, regs::TOLD_MAGIC);
    put(
        told,
        regs::TOLD_SIZE_AT,
        regs::TOLD_BYTES | regs::TOLD_VERSION,
    );
    put_long(told, regs::TOLD_DUMP_AT, dump);
    put(told, regs::TOLD_DUMP_BYTES_AT, regs::PMU_DUMP_BYTES);
    put(told, regs::TOLD_CLOCK_AT, regs::TOLD_CLOCK_HZ);
    for (at, place, bytes) in [
        (regs::TOLD_TRACE_AT, trace, regs::PMU_TRACE_BYTES),
        (regs::TOLD_SURFACE_AT, surface, regs::PMU_SURFACE_BYTES),
    ] {
        put_long(told, at, place);
        put(told, at + 8, through_tables(bytes));
    }
    // The region lies far too low for this to be cut.
    let page = (instance >> regs::PAGE_SHIFT) as u32;
    put(told, regs::TOLD_INSTANCE_AT, page | regs::TOLD_INSTANCE);
    Ok((pieces, tables))
}

/// An instance block for one address space, whose page tables begin at `root`.
fn fill_instance(block: &mut Piece, root: u64) {
    // The low bits of a page's address are free for the form.
    let root = root | u64::from(regs::INSTANCE_ROOT_FORM);
    put_long(block, regs::INSTANCE_ROOT_AT, root);
    put(block, regs::INSTANCE_MARK_AT, regs::INSTANCE_MARK);
    put(block, regs::INSTANCE_IN_USE_AT, 1);
    let spaces = (regs::INSTANCE_SPACES_AT..).step_by(regs::INSTANCE_SPACE_BYTES);
    for at in spaces.clone().take(regs::INSTANCE_SPACES).skip(1) {
        put(block, at, regs::INSTANCE_NO_SPACE);
    }
    put_long(block, regs::INSTANCE_SPACES_AT, root);
}
