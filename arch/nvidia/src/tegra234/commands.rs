// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The commands that the first channel ever gets: two short lists.
//!
//! **No physical address can be said here.** The copy engine could take one,
//! and that would go round our page tables, the only fence there is. So there
//! is no function that takes an address or the number of a method: the two lists
//! are all there is, at the GPU's addresses in `regs.rs`, which only our page
//! tables give a meaning. `channel_walk.rs` reads the result again.

use super::regs;

/// How the copy is launched, and who tells its end. The person at the board
/// chooses by a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// NVIDIA's launch word without its two bits for physical addresses. The
    /// host writes the mark when the engine is idle.
    HostMark,
    /// The launch word that EwokOS has seen to work: the engine writes the
    /// mark itself.
    OwnMark,
}

impl Form {
    pub(super) const fn launch(self) -> u32 {
        match self {
            Self::HostMark => regs::LAUNCH_HOST_MARK,
            Self::OwnMark => regs::LAUNCH_OWN_MARK,
        }
    }
}

/// A list, with the number that its mark leaves in memory.
#[derive(Debug, Clone, Copy)]
pub(super) enum List {
    /// Only leave mark A.
    Mark(u32),
    /// Copy the source to the target, then leave mark B.
    Copy(Form, u32),
}

/// The words of the longest list.
pub(super) const MOST: usize = 24;

struct Words {
    all: [u32; MOST],
    count: usize,
}

impl Words {
    fn push(&mut self, word: u32) {
        self.all[self.count] = word;
        self.count += 1;
    }

    /// One command: values for this method and those after it.
    fn command(&mut self, subchannel: u32, method: u32, values: &[u32]) {
        self.push(
            regs::COMMAND_IN_A_ROW
                | (values.len() as u32) << regs::COMMAND_COUNT_SHIFT
                | subchannel << regs::COMMAND_SUBCHANNEL_SHIFT
                | (method / 4),
        );
        for value in values {
            self.push(*value);
        }
    }

    /// The host leaves a mark. One command for each value, as NVIDIA's driver
    /// does it.
    fn mark(&mut self, place: u64, number: u32, when: u32) {
        let values = [place as u32, (place >> 32) as u32, number, 0, when];
        for (index, value) in (0..).zip(values) {
            self.command(0, regs::METHOD_MARK + index * 4, &[value]);
        }
    }
}

impl List {
    /// The words, and how many.
    pub fn words(self) -> ([u32; MOST], usize) {
        let mut words = Words {
            all: [0; MOST],
            count: 0,
        };
        match self {
            Self::Mark(number) => words.mark(regs::MARKS_PLACE, number, regs::MARK_NOW),
            Self::Copy(form, number) => {
                let mark = regs::MARKS_PLACE + regs::MARK_B_AT as u64;
                copy(&mut words, form, mark, number);
                if form == Form::HostMark {
                    words.mark(mark, number, regs::MARK_WHEN_IDLE);
                }
            }
        }
        (words.all, words.count)
    }
}

fn copy(words: &mut Words, form: Form, mark: u64, number: u32) {
    const ENGINE: u32 = regs::COPY_SUBCHANNEL;
    let halves = |place: u64| [(place >> 32) as u32, place as u32];
    let bytes = regs::COPY_BYTES as u32;
    let before = regs::COPY_BYTES as u64;
    words.command(ENGINE, regs::METHOD_CLASS, &[regs::COPY_CLASS]);
    if form == Form::OwnMark {
        let [high, low] = halves(mark);
        words.command(ENGINE, regs::METHOD_COPY_MARK, &[high, low, number]);
    }
    let source = halves(regs::SOURCE_PLACE + before);
    words.command(ENGINE, regs::METHOD_SOURCE, &source);
    // The target, the bytes from line to line on both sides, the bytes of a
    // line, and one line.
    let [high, low] = halves(regs::TARGET_PLACE + before);
    let rest = [high, low, bytes, bytes, bytes, 1];
    words.command(ENGINE, regs::METHOD_TARGET, &rest);
    words.command(ENGINE, regs::METHOD_LAUNCH, &[form.launch()]);
}
