// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The weights of a model in the window of high memory (`region::Window`): how
//! they get there, and how anybody knows that they are still the same.
//!
//! **They are written before step 1,** when the GPU has neither power nor an
//! address of ours, in parts of 1 MiB with a look at the temperature between.
//! Each part is cleaned to memory and read again from there. From then on nobody
//! writes to this memory: the CPU has no way to do it, and the GPU's tables show
//! it read-only.
//!
//! **A checksum for each part** is kept, so that a look at all of them says not
//! only that something has changed but also where.
//!
//! What the weights are is not known here. `fill` takes them word by word, and
//! `copy_in` has a [`Model`] write its own, which then also looks at them where
//! they lie.

use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

use super::answer::Model;
use super::region::{Ours, Piece};
use super::steps::{Board, Failure};
use super::vector::Wrong;

/// Bytes that are written or looked at in one turn.
pub(super) const PART: usize = 1 << 20;

/// Weights that were written, with the checksum of each part.
#[derive(Debug)]
pub(super) struct Weights {
    piece: Piece,
    sums: Vec<u64>,
}

/// Changes with each single word, and with their order.
fn add(sum: u64, word: u64) -> u64 {
    // Multiplied by an odd number, so no step loses anything.
    (sum.rotate_left(5) ^ word).wrapping_mul(1_099_511_628_211)
}

impl Weights {
    /// Fill all of the window. `word` says what is in each eight bytes, counted
    /// from 0. `None` if there is no window, or if it was filled before.
    #[inline(never)]
    pub fn fill<B: Board>(
        board: &mut B,
        word: impl Fn(usize) -> u64,
    ) -> Result<Option<Self>, Failure> {
        let piece = board.window().and_then(|window| window.take_weights());
        let Some(piece) = piece else {
            return Ok(None);
        };
        let mut weights = Self {
            piece,
            sums: Vec::new(),
        };
        let count = weights.parts().count();
        let reserved = weights.sums.try_reserve_exact(count);
        reserved.map_err(|_| Failure::NoMemory)?;
        for start in weights.parts() {
            // Before the first one, too: nothing has begun yet.
            board.boundary().map_err(Failure::Stopped)?;
            let part = weights.part(start);
            let mut sum = 0;
            let bytes = weights.piece.bytes()[part].chunks_exact_mut(8);
            for (at, bytes) in (start / 8..).zip(bytes) {
                let word = word(at);
                sum = add(sum, word);
                bytes.copy_from_slice(&word.to_le_bytes());
            }
            weights.sums.push(sum);
            let looked = weights.look(start, |part| board.clean_and_invalidate(part));
            looked.map_err(|_| Failure::Weights(weights.piece.address() + start as u64))?;
        }
        Ok(Some(weights))
    }

    /// The same with the weights of a model from the first byte on, and zeros
    /// behind them. The model checks them when all of them were written, as
    /// memory has them. `why` gets what the model says if it does not like them.
    #[inline(never)]
    pub fn copy_in<B: Board>(
        board: &mut B,
        model: &dyn Model,
        why: &mut Option<String>,
    ) -> Result<Option<Self>, Failure> {
        const WRONG: Failure = Failure::Answer("the copy of the weights is not right");
        let piece = board.window().and_then(|window| window.take_weights());
        let Some(piece) = piece else {
            return Ok(None);
        };
        let mut weights = Self {
            piece,
            sums: Vec::new(),
        };
        let bytes = model.bytes();
        if bytes as u64 > weights.piece.length() {
            return Err(Failure::NoMemory);
        }
        let reserved = weights.sums.try_reserve_exact(weights.parts().count());
        reserved.map_err(|_| Failure::NoMemory)?;
        // Before the first byte, too: nothing has begun yet.
        board.boundary().map_err(Failure::Stopped)?;

        let mut gate = Ok(());
        let mut go_on = |board: &mut B| {
            gate = board.boundary();
            gate.is_ok()
        };
        let (copy, rest) = weights.piece.bytes().split_at_mut(bytes);
        let filled = model.fill(copy, &mut || go_on(board));
        if filled.is_ok() {
            // Ends early when the gate is closed.
            let _ = rest.chunks_mut(PART).all(|part| {
                part.fill(0);
                go_on(board)
            });
        }
        gate.map_err(Failure::Stopped)?;
        if let Err(text) = filled {
            *why = Some(text);
            return Err(WRONG);
        }

        for start in weights.parts() {
            let part = weights.part(start);
            if let Some(memory) = weights.piece.part(start, part.len()) {
                board.clean_and_invalidate(memory);
            }
            let view = weights.piece.view();
            let mut words = part.step_by(8).map(|at| view.long(at));
            let sum = words.try_fold(0, |sum, word| Some(add(sum, word?)));
            weights.sums.push(sum.ok_or(WRONG)?);
            board.boundary().map_err(Failure::Stopped)?;
        }
        let mut gate = Ok(());
        let checked = model.check(&weights.piece.bytes()[..bytes], &mut || {
            gate = board.boundary();
            gate.is_ok()
        });
        gate.map_err(Failure::Stopped)?;
        if let Err(text) = checked {
            *why = Some(text);
            return Err(WRONG);
        }
        for start in weights.parts() {
            let part = weights.part(start);
            let rest = part.start.max(bytes)..part.end.max(bytes);
            if weights.piece.view().not_zero(rest).is_some() {
                return Err(WRONG);
            }
            board.boundary().map_err(Failure::Stopped)?;
        }
        Ok(Some(weights))
    }

    pub const fn piece(&self) -> &Piece {
        &self.piece
    }

    /// Where each part begins.
    pub fn parts(&self) -> impl Iterator<Item = usize> + use<> {
        (0..self.piece.length() as usize).step_by(PART)
    }

    fn part(&self, start: usize) -> Range<usize> {
        start..(start + PART).min(self.piece.length() as usize)
    }

    /// Whether a part is what was written there, as memory has it.
    pub fn look(&self, start: usize, mut clean: impl FnMut(Ours)) -> Result<(), Wrong> {
        let part = self.part(start);
        if let Some(memory) = self.piece.part(start, part.len()) {
            clean(memory);
        }
        let view = self.piece.view();
        let mut words = part.step_by(8).map(|at| view.long(at));
        let sum = words.try_fold(0, |sum, word| Some(add(sum, word?)));
        match self.sums.get(start / PART) {
            Some(wanted) if sum == Some(*wanted) => Ok(()),
            _ => Err(Wrong::Changed("a MiB of the weights in high memory", start)),
        }
    }
}
