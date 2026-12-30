// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! Everything the kernels need from the GPU that Rust has no safe or complete
//! word for. All assembly of this crate is in this file.
//!
//! Rules for [`barrier`], because the compiler does not know that a kernel
//! holding one may not be rearranged around it (design decision 13):
//! - call it directly in a kernel, never under a condition or in a loop;
//! - declare the number of calls with [`declare_kernel!`];
//! - test the kernel with several block sizes against the CPU.
//!
//! The build script checks the first two in the compiled PTX.

use core::arch::{asm, global_asm, nvptx};

/// Declares a kernel and how many barriers it holds. The line ends up as a
/// comment in the PTX, where the build script compares it with the code.
macro_rules! declare_kernel {
    ($name:ident, barriers = $barriers:literal) => {
        core::arch::global_asm!(concat!(
            "// smallaios-kernel ",
            stringify!($name),
            " barriers=",
            $barriers
        ));
    };
}
pub(crate) use declare_kernel;

/// Words of shared memory: one for each thread of the largest block.
pub const SHARED_WORDS: u32 = 1024;

global_asm!(
    ".shared .align 16 .b8 smallaios_shared[{}];",
    const SHARED_WORDS * 4
);

/// This thread's number in its block.
#[inline(always)]
pub fn thread() -> u32 {
    // SAFETY: reads a special register that every thread has.
    unsafe { nvptx::_thread_idx_x() }
}

/// Threads in each block.
#[inline(always)]
pub fn threads() -> u32 {
    // SAFETY: as in `thread`.
    unsafe { nvptx::_block_dim_x() }
}

/// This block's number in the launch.
#[inline(always)]
pub fn block() -> u32 {
    // SAFETY: as in `thread`.
    unsafe { nvptx::_block_idx_x() }
}

/// This thread's number in the launch.
#[inline(always)]
pub fn index() -> u32 {
    block() * threads() + thread()
}

/// Waits until every thread of the block is here. What they wrote to shared
/// memory before can be read afterwards.
///
/// # Safety
/// Every thread of the block must reach it, equally often. See the rules above.
#[inline(always)]
pub unsafe fn barrier() {
    nvptx::_syncthreads();
}

/// Writes one word of the block's shared memory.
///
/// # Safety
/// `word` is below [`SHARED_WORDS`], and no other thread uses it until the
/// next barrier.
#[inline(always)]
pub unsafe fn shared_store(word: u32, value: u32) {
    asm!(
        "{{ .reg .b32 at; mov.b32 at, smallaios_shared; add.u32 at, at, {offset};",
        "st.shared.b32 [at], {value}; }}",
        offset = in(reg32) word * 4,
        value = in(reg32) value,
    );
}

/// Reads one word of the block's shared memory.
///
/// # Safety
/// `word` is below [`SHARED_WORDS`], was written before the last barrier, and
/// no thread writes it until the next one.
#[inline(always)]
pub unsafe fn shared_load(word: u32) -> u32 {
    let value: u32;
    asm!(
        "{{ .reg .b32 at; mov.b32 at, smallaios_shared; add.u32 at, at, {offset};",
        "ld.shared.b32 {value}, [at]; }}",
        offset = in(reg32) word * 4,
        value = out(reg32) value,
    );
    value
}

/// `a * b + c`, rounded once.
#[inline(always)]
pub fn fma(a: f32, b: f32, c: f32) -> f32 {
    let result: u32;
    // SAFETY: arithmetic on registers only.
    unsafe {
        asm!(
            "fma.rn.f32 {}, {}, {}, {};",
            out(reg32) result,
            in(reg32) a.to_bits(),
            in(reg32) b.to_bits(),
            in(reg32) c.to_bits(),
            options(pure, nomem, nostack),
        );
    }
    f32::from_bits(result)
}

/// Four numbers from global memory with one access. Four single ones would make
/// a warp read the same 32 bytes four times where no cache keeps them.
///
/// # Safety
/// `at` is aligned to 16 bytes, and the kernel may read 16 bytes there.
#[inline(always)]
pub unsafe fn load4(at: *const f32) -> [f32; 4] {
    let (a, b, c, d): (u32, u32, u32, u32);
    asm!(
        "ld.global.v4.b32 {{{}, {}, {}, {}}}, [{}];",
        out(reg32) a,
        out(reg32) b,
        out(reg32) c,
        out(reg32) d,
        in(reg64) at,
        options(pure, readonly, nostack),
    );
    [a, b, c, d].map(f32::from_bits)
}
