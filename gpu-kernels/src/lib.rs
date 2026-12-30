// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! SmallAIOS's GPU kernels, in Rust (OpenSpec orin-ga10b-compute-v1, design
//! decision 13). See README.md for the build and the tests.
//!
//! There is deliberately no panic handler: code that can panic then calls a
//! function that does not exist, and the build script refuses it.

#![no_std]
#![feature(abi_ptx, asm_experimental_arch, stdarch_nvptx)]

mod gpu;

use gpu::{
    barrier, block, declare_kernel, fma, index, load4, shared_load, shared_store, thread, threads,
};

/// One step of a generator that visits all 2^32 values before it repeats, so
/// an unfinished run never has the value of the finished one. After n steps
/// from x it is x * M^n + (M^n - 1) / (M - 1): the CPU needs no loop.
#[inline(always)]
fn step(x: u32) -> u32 {
    x.wrapping_mul(0x9E37_79B1).wrapping_add(1)
}

/// So many steps from `x`.
#[inline(always)]
fn work(mut x: u32, rounds: u32) -> u32 {
    let mut i = 0;
    while i < rounds {
        x = step(x);
        i += 1;
    }
    x
}

declare_kernel!(vector_add, barriers = 0);
/// `c[i] = a[i] + b[i]` for `i < n`, one element for each thread.
///
/// # Safety
/// All three have `n` elements, and `c` overlaps nothing in use.
#[no_mangle]
pub unsafe extern "ptx-kernel" fn vector_add(a: *const f32, b: *const f32, c: *mut f32, n: u32) {
    let i = index();
    if i < n {
        let i = i as usize;
        *c.add(i) = *a.add(i) + *b.add(i);
    }
}

declare_kernel!(block_dot, barriers = 1);
/// `out[k]` = sum of `a[i] * b[i]` over the `per_block` elements of block `k`.
/// Threads take turns at the elements, and meet in shared memory.
///
/// # Safety
/// `a` and `b` have `per_block` elements for each block, `out` one.
#[no_mangle]
pub unsafe extern "ptx-kernel" fn block_dot(
    a: *const f32,
    b: *const f32,
    out: *mut f32,
    per_block: u32,
) {
    let first = block() as usize * per_block as usize;
    let mut sum = 0.0;
    let mut i = thread();
    while i < per_block {
        let at = first + i as usize;
        sum = fma(*a.add(at), *b.add(at), sum);
        i += threads();
    }
    shared_store(thread(), sum.to_bits());
    barrier();
    if thread() == 0 {
        let mut total = 0.0;
        let mut i = 0;
        while i < threads() {
            total += f32::from_bits(shared_load(i));
            i += 1;
        }
        *out.add(block() as usize) = total;
    }
}

declare_kernel!(pass_on, barriers = 1);
/// Thread `t` of a block works for `t * rounds` steps from its number in the
/// launch, and gives the value to thread `t - 1`, which writes it to `out`.
/// Each needs the result of a slower one, so a barrier that does not hold shows
/// at once in blocks of more than 32 threads. In [`block_dot`] it does not.
///
/// # Safety
/// `out` has one element for each thread of the launch.
#[no_mangle]
pub unsafe extern "ptx-kernel" fn pass_on(out: *mut u32, rounds: u32) {
    shared_store(thread(), work(index(), thread() * rounds));
    barrier();
    let from = (thread() + 1) % threads();
    *out.add(index() as usize) = shared_load(from);
}

declare_kernel!(write_last, barriers = 0);
/// Works for `rounds` steps and writes `out[i]` as the very last thing: the
/// step function applied `rounds` times to `i`. Shows whether a launch is
/// reported as finished too early (design decision 14).
///
/// # Safety
/// `out` has one element for each thread of the launch.
#[no_mangle]
pub unsafe extern "ptx-kernel" fn write_last(out: *mut u32, rounds: u32) {
    out.add(index() as usize)
        .write_volatile(work(index(), rounds));
}

declare_kernel!(endless, barriers = 0);
/// Writes [`STARTED`] and then never ends, if `limit` is 0. Any other `limit`
/// ends it after so many steps with [`write_last`]'s value, for tests on a GPU
/// that must not hang.
///
/// # Safety
/// `out` has one element for each thread of the launch. With a `limit` of 0
/// the caller must be able to stop the GPU.
#[no_mangle]
pub unsafe extern "ptx-kernel" fn endless(out: *mut u32, limit: u32) {
    let out = out.add(index() as usize);
    out.write_volatile(STARTED);
    let mut x = index();
    let mut i = 0;
    loop {
        x = step(x);
        i += 1;
        if limit != 0 && i == limit {
            break;
        }
    }
    out.write_volatile(x);
}

/// What [`endless`] writes before its loop.
pub const STARTED: u32 = 0x5354_4152;

/// The lower of two BF16 in a word.
#[inline(always)]
fn low(word: u32) -> f32 {
    f32::from_bits(word << 16)
}

/// The upper one.
#[inline(always)]
fn high(word: u32) -> f32 {
    f32::from_bits(word & 0xffff_0000)
}

declare_kernel!(mv_panel, barriers = 0);
/// `y[row]` = sum over c of `w[row][c] * x[c]`, one thread for each row.
///
/// `w` stands in panels of 32 rows: the 64-bit word (panel, c / 4, row % 32)
/// has four BF16 of one row, the first in the lowest bits. So the 32 threads of
/// a warp read 256 bytes in a row, whether or not a cache keeps anything.
///
/// Four sums, for c % 4 = 0 to 3, each rounded once for each product, then
/// `(a + b) + (c + d)`.
///
/// # Safety
/// `cols` is a multiple of 4. `w` has all rows of its last panel, aligned to 8
/// bytes; `x` has `cols` numbers, aligned to 16 bytes; `y` has `rows` and
/// overlaps nothing in use.
#[no_mangle]
pub unsafe extern "ptx-kernel" fn mv_panel(
    w: *const u64,
    x: *const f32,
    y: *mut f32,
    rows: u32,
    cols: u32,
) {
    let row = index();
    if row < rows {
        let panel = (row / 32) as usize * (cols / 4) as usize * 32;
        let mut w = w.add(panel + (row % 32) as usize);
        let mut x = x;
        let (mut a, mut b, mut c, mut d) = (0f32, 0f32, 0f32, 0f32);
        let mut i = 0;
        while i < cols {
            let four = *w;
            let (first, second) = (four as u32, (four >> 32) as u32);
            let [x0, x1, x2, x3] = load4(x);
            a = fma(low(first), x0, a);
            b = fma(high(first), x1, b);
            c = fma(low(second), x2, c);
            d = fma(high(second), x3, d);
            w = w.add(32);
            x = x.add(4);
            i += 4;
        }
        *y.add(row as usize) = (a + b) + (c + d);
    }
}
