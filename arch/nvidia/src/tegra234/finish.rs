// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! What the CPU does between the doorbell of a launch and the first look at its
//! results (design decision 14). The first half of the sequence is done by the
//! GPU, see `launch_commands.rs`: wait until idle, write the shader's caches
//! back, leave the mark. Then, in this order and no other:
//!
//! 1. wait for the mark,
//! 2. flush what the GPU still holds: memory, cache, memory, as after step 4,
//! 3. drop the CPU's own copies of what the kernel may have written.
//!
//! [`Finished`] comes only from here, and only it has the memory for the next
//! launch.

use super::launch_walk::{CheckedLaunch, Idle};
use super::region::Ours;
use super::regs::{self, Register};

/// The three things that need the board. Step 8 does them with its window.
pub(super) trait Hands {
    type Failure;
    /// Wait until the first word there is this number. Clean and invalidate
    /// before each look. An error if it does not come in time.
    fn wait_for(&mut self, mark: Ours, number: u32) -> Result<(), Self::Failure>;
    /// Write to one of the flush registers, and wait until it is done.
    fn flush(&mut self, register: Register) -> Result<(), Self::Failure>;
    /// Drop the CPU's copies. The CPU has written nothing there since it was
    /// cleaned, so a clean before that writes nothing.
    fn invalidate(&mut self, memory: Ours);
}

/// A launch that has ended, with its results where the CPU can see them.
#[derive(Debug)]
pub(super) struct Finished<'a> {
    memory: Idle<'a>,
}

impl<'a> Finished<'a> {
    /// The memory for the next launch.
    pub fn into_idle(self) -> Idle<'a> {
        self.memory
    }
}

/// The CPU's half of the sequence. After an error nobody knows whether the
/// kernel still runs, so the memory does not come back.
pub(super) fn finish<'a, H: Hands>(
    hands: &mut H,
    launch: CheckedLaunch<'a>,
) -> Result<Finished<'a>, H::Failure> {
    let (mark, number) = launch.mark();
    hands.wait_for(mark, number)?;
    for register in [regs::MEMORY_FLUSH, regs::CACHE_FLUSH, regs::MEMORY_FLUSH] {
        hands.flush(register)?;
    }
    for memory in launch.outputs() {
        hands.invalidate(memory);
    }
    hands.invalidate(launch.descriptors());
    Ok(Finished {
        memory: launch.ended(),
    })
}
