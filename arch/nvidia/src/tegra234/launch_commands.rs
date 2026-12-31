// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The commands of the graphics engine's channel: two lists for step 7, and
//! the one that starts a kernel and tells its end (design decision 14): start,
//! wait until the engine is idle, write the shader's caches back, and only then
//! leave the mark.
//!
//! As in `commands.rs`, no function here takes the number of a method.
//! `launch_walk.rs` and `context_walk.rs` read the results again.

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
    Some(list(&commands))
}

/// Words of the first list of step 7, and of the second.
pub(super) const FIRST_WORDS: usize = 10;
pub(super) const SECOND_WORDS: usize = 18;

/// The host leaves the first mark: the channel is scheduled, and its commands
/// are read. The engine's class is not needed for that.
pub(super) fn first(mark: u64, number: u32) -> [u32; FIRST_WORDS] {
    const AT: u32 = regs::METHOD_MARK;
    // One command for each value, as NVIDIA's driver does it.
    list(&[
        (AT, &[mark as u32]),
        (AT + 4, &[(mark >> 32) as u32]),
        (AT + 8, &[number]),
        (AT + 12, &[0]),
        (AT + 16, &[regs::MARK_NOW]),
    ])
}

/// The compute class sets where its two windows are, drops its caches, waits
/// until the engine is idle and leaves the second mark. So a mark there says
/// that a context with this class was loaded.
pub(super) fn second(mark: u64, number: u32) -> [u32; SECOND_WORDS] {
    let window = |place: u64| [(place >> 32) as u32, place as u32];
    let report = [
        number,
        0,
        mark as u32,
        (mark >> 32) as u32,
        regs::REPORT_ONE_WORD,
    ];
    list(&[
        (regs::METHOD_CLASS, &[regs::COMPUTE_CLASS]),
        (regs::METHOD_SHARED_WINDOW, &window(regs::SHARED_WINDOW)),
        (regs::METHOD_LOCAL_WINDOW, &window(regs::LOCAL_WINDOW)),
        (regs::METHOD_SHADER_CACHES, &[regs::DROP_ALL]),
        (regs::METHOD_WAIT, &[0]),
        (regs::METHOD_REPORT, &report),
    ])
}

/// Commands, each a method and the values for it and those after it.
fn list<const WORDS: usize>(commands: &[(u32, &[u32])]) -> [u32; WORDS] {
    let mut words = [0; WORDS];
    let mut free = words.iter_mut();
    for (method, values) in commands.iter().copied() {
        let header = regs::COMMAND_IN_A_ROW
            | (values.len() as u32) << regs::COMMAND_COUNT_SHIFT
            | regs::COMPUTE_SUBCHANNEL << regs::COMMAND_SUBCHANNEL_SHIFT
            | (method / 4);
        // In this order: the words end first, and take no free place with them.
        for (word, free) in [header].iter().chain(values).zip(&mut free) {
            *free = *word;
        }
    }
    words
}
