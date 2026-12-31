// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The part of an instance block that says where page tables are. The PMU's
//! has no other, that of a channel has one for the host as well.

use super::region::Piece;
use super::regs;

pub(super) fn put(piece: &mut Piece, at: usize, word: u32) {
    piece.bytes()[at..][..4].copy_from_slice(&word.to_le_bytes());
}

/// The lower half first.
pub(super) fn put_long(piece: &mut Piece, at: usize, long: u64) {
    piece.bytes()[at..][..8].copy_from_slice(&long.to_le_bytes());
}

/// An instance block for one address space, whose page tables begin at `root`.
pub(super) fn fill_instance(block: &mut Piece, root: u64) {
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
