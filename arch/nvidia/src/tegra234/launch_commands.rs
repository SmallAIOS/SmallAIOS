// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The one list of commands that starts a kernel and tells its end (design
//! decision 14): start, wait until the engine is idle, write the shader's
//! caches back, and only then leave the mark.
//!
//! As in `commands.rs`, no function here takes the number of a method.
//! `launch_walk.rs` reads the result again.

use super::regs;

/// Words of the list.
pub(super) const WORDS: usize = 14;

/// The list. Both places are the GPU's addresses. None if the descriptor's
/// cannot be said in a command.
pub(super) fn words(descriptor: u64, mark: u64, number: u32) -> Option<[u32; WORDS]> {
    let shifted = u32::try_from(descriptor >> regs::DESCRIPTOR_SHIFT).ok()?;
    if shifted == 0 || u64::from(shifted) << regs::DESCRIPTOR_SHIFT != descriptor {
        return None;
    }
    let report = [
        number,
        0,
        mark as u32,
        (mark >> 32) as u32,
        regs::REPORT_FOUR_WORDS,
    ];
    let commands: [(u32, &[u32]); 5] = [
        (regs::METHOD_DESCRIPTOR, &[shifted]),
        (regs::METHOD_START, &[regs::START_FRESH]),
        (regs::METHOD_WAIT, &[0]),
        (regs::METHOD_SHADER_CACHES, &[regs::WRITE_BACK_AND_DROP]),
        (regs::METHOD_REPORT, &report),
    ];
    let mut words = [0; WORDS];
    let mut free = words.iter_mut();
    for (method, values) in commands {
        let header = regs::COMMAND_IN_A_ROW
            | (values.len() as u32) << regs::COMMAND_COUNT_SHIFT
            | regs::COMPUTE_SUBCHANNEL << regs::COMMAND_SUBCHANNEL_SHIFT
            | (method / 4);
        // In this order: the words end first, and take no free place with them.
        for (word, free) in [header].iter().chain(values).zip(&mut free) {
            *free = *word;
        }
    }
    Some(words)
}
