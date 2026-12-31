// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

extern crate std;

use super::*;
use crate::contract::WeightBytes;
use alloc::vec;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const NAN: f32 = f32::NAN;
const INF: f32 = f32::INFINITY;

fn f32_bytes(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn bf16_bytes(values: &[f32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|v| ((v.to_bits() >> 16) as u16).to_le_bytes())
        .collect()
}

/// Store `values` in both float encodings.
fn both(cpu: &mut CpuBackend, rows: usize, cols: usize, values: &[f32]) -> [WeightHandle; 2] {
    [
        (WeightEncoding::F32, f32_bytes(values)),
        (WeightEncoding::Bf16, bf16_bytes(values)),
    ]
    .map(|(encoding, bytes)| {
        cpu.prepare_weight(Weight::float(
            rows,
            cols,
            encoding,
            WeightBytes::owned(bytes),
        ))
        .unwrap()
    })
}

fn run(cpu: &mut CpuBackend, call: KernelCall, operands: &[Operand<'_>], n: usize) -> Vec<f32> {
    let mut out = vec![7.0; n];
    cpu.dispatch(&call, operands, Output::F32(&mut out))
        .unwrap();
    out
}

#[track_caller]
fn assert_close(got: &[f32], want: &[f32]) {
    assert_eq!(got.len(), want.len());
    for (g, w) in got.iter().zip(want) {
        assert!(
            (g - w).abs() <= 1e-6 * w.abs().max(1.0) || (g.is_nan() && w.is_nan()) || g == w,
            "{got:?} != {want:?}"
        );
    }
}

/// Deterministic values in [-1, 1).
fn noise(n: usize, seed: u32) -> Vec<f32> {
    let mut state = seed.wrapping_mul(0x9E37_79B9) | 1;
    (0..n)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as f32 / 2_147_483_648.0 - 1.0
        })
        .collect()
}

#[test]
fn embed_selects_and_scales_rows() {
    let mut cpu = CpuBackend::default();
    let handles = both(&mut cpu, 3, 2, &[1.0, 2.0, 3.0, 4.0, 5.0, INF]);
    for (handle, encoding) in handles.into_iter().zip(FLOAT) {
        let call = KernelCall::Embed {
            tokens: 3,
            vocab: 3,
            width: 2,
            encoding: *encoding,
            scale: 0.5,
        };
        let operands = [Operand::Tokens(&[2, 0, 2]), Operand::Weight(handle)];
        assert_eq!(
            run(&mut cpu, call, &operands, 6),
            [2.5, INF, 0.5, 1.0, 2.5, INF]
        );
    }
}

#[test]
fn linear_multiplies_by_the_transposed_weight() {
    let mut cpu = CpuBackend::default();
    // w = [[1, 2, 3], [-1, 0, 0.5]]
    let handles = both(&mut cpu, 2, 3, &[1.0, 2.0, 3.0, -1.0, 0.0, 0.5]);
    for (handle, encoding) in handles.into_iter().zip(FLOAT) {
        let call = KernelCall::Linear {
            rows: 2,
            input: 3,
            output: 2,
            encoding: *encoding,
            scale: 2.0,
        };
        let w = Operand::Weight(handle);
        let x = [1.0, 1.0, 1.0, 2.0, 0.0, -4.0];
        assert_eq!(
            run(&mut cpu, call, &[Operand::F32(&x), w], 4),
            [12.0, -1.0, -20.0, -8.0]
        );
        // Infinity times the zero weight is NaN; the other row stays
        // infinite, and the clean row is untouched.
        let x = [1.0, INF, 1.0, 2.0, 0.0, -4.0];
        assert_close(
            &run(&mut cpu, call, &[Operand::F32(&x), w], 4),
            &[INF, NAN, -20.0, -8.0],
        );
    }
}

#[test]
fn rms_norm_scales_each_row() {
    let mut cpu = CpuBackend::default();
    let handles = both(&mut cpu, 1, 2, &[1.0, 2.0]);
    for (handle, encoding) in handles.into_iter().zip(FLOAT) {
        let call = KernelCall::RmsNorm {
            rows: 3,
            width: 2,
            encoding: *encoding,
            epsilon: 0.0,
        };
        // Mean squares 1, 25 and infinite.
        let x = [1.0, -1.0, 7.0, 1.0, INF, 1.0];
        let operands = [Operand::F32(&x), Operand::Weight(handle)];
        assert_close(
            &run(&mut cpu, call, &operands, 6),
            &[1.0, -2.0, 1.4, 0.4, NAN, 0.0],
        );
    }
}

#[test]
fn rms_norm_epsilon_keeps_a_zero_row_finite() {
    let mut cpu = CpuBackend::default();
    let [handle, _] = both(&mut cpu, 1, 2, &[1.0, 2.0]);
    let call = |epsilon| KernelCall::RmsNorm {
        rows: 1,
        width: 2,
        encoding: WeightEncoding::F32,
        epsilon,
    };
    let operands = [Operand::F32(&[0.0, 0.0]), Operand::Weight(handle)];
    assert_eq!(run(&mut cpu, call(1e-5), &operands, 2), [0.0, 0.0]);
    assert_close(&run(&mut cpu, call(0.0), &operands, 2), &[NAN, NAN]);
}

#[test]
fn rope_rotates_half_split_pairs() {
    let mut cpu = CpuBackend::default();
    let call = |rows, position| KernelCall::Rope {
        rows,
        heads: 1,
        head_dim: 4,
        theta: 10_000.0,
        position,
    };
    let x = [1.0, 2.0, 3.0, 4.0];
    // Position 0 is the identity.
    assert_eq!(run(&mut cpu, call(1, 0), &[Operand::F32(&x)], 4), x);
    // Position 3: angles 3 and 0.03 for pairs (0, 2) and (1, 3).
    let (s0, c0) = 3.0f32.sin_cos();
    let (s1, c1) = 0.03f32.sin_cos();
    let want = [
        c0 - 3.0 * s0,
        2.0 * c1 - 4.0 * s1,
        3.0 * c0 + s0,
        4.0 * c1 + 2.0 * s1,
    ];
    assert_close(&run(&mut cpu, call(1, 3), &[Operand::F32(&x)], 4), &want);
    // The second row of a call is one position further.
    let two = [x, x].concat();
    let out = run(&mut cpu, call(2, 2), &[Operand::F32(&two)], 8);
    assert_close(&out[4..], &want);
    // A NaN reaches its own pair only.
    let out = run(
        &mut cpu,
        call(1, 3),
        &[Operand::F32(&[NAN, 2.0, 3.0, 4.0])],
        4,
    );
    assert_close(&out, &[NAN, want[1], NAN, want[3]]);
}

#[test]
fn gated_silu_and_add_scaled() {
    let mut cpu = CpuBackend::default();
    let gate = [0.0, 1.0, -1.0, -1000.0, INF, -INF];
    let up = [5.0, 2.0, 2.0, 1.0, 1.0, 1.0];
    let silu = 1.0f32 / (1.0 + (-1.0f32).exp());
    assert_close(
        &run(
            &mut cpu,
            KernelCall::GatedSilu { len: 6 },
            &[Operand::F32(&gate), Operand::F32(&up)],
            6,
        ),
        &[0.0, 2.0 * silu, 2.0 * (silu - 1.0), 0.0, INF, NAN],
    );
    assert_close(
        &run(
            &mut cpu,
            KernelCall::AddScaled { len: 3, alpha: 0.5 },
            &[
                Operand::F32(&[1.0, 2.0, INF]),
                Operand::F32(&[4.0, NAN, -INF]),
            ],
            3,
        ),
        &[3.0, NAN, NAN],
    );
}

#[test]
fn select_breaks_ties_by_index_and_ranks_nan_last() {
    let mut cpu = CpuBackend::default();
    let mut select = |logits: &[f32], k: usize| {
        let mut out = vec![99u32; k];
        let call = KernelCall::Select {
            len: logits.len(),
            k,
        };
        cpu.dispatch(&call, &[Operand::F32(logits)], Output::Indices(&mut out))
            .unwrap();
        out
    };
    assert_eq!(select(&[1.0, 3.0, 3.0, 2.0], 1), [1]);
    assert_eq!(select(&[1.0, 3.0, 3.0, 2.0], 4), [1, 2, 3, 0]);
    assert_eq!(select(&[0.0, -0.0, 0.0], 3), [0, 1, 2]);
    assert_eq!(select(&[NAN, -INF, NAN, INF], 4), [3, 1, 0, 2]);
    assert_eq!(select(&[NAN, NAN], 1), [0]);
    // Against a full sort.
    let logits: Vec<f32> = noise(500, 3).iter().map(|v| (v * 20.0).trunc()).collect();
    let mut expected: Vec<u32> = (0..500).collect();
    // A stable sort keeps index order among equal values.
    expected.sort_by(|&a, &b| {
        let (a, b) = (logits[a as usize], logits[b as usize]);
        b.partial_cmp(&a).unwrap()
    });
    assert_eq!(select(&logits, 40), expected[..40]);
}

const HEADS: usize = 4;
const KV_HEADS: usize = 2;
const DIM: usize = 3;

fn attention_call(rows: usize, layer: usize) -> KernelCall {
    KernelCall::Attention {
        rows,
        heads: HEADS,
        kv_heads: KV_HEADS,
        head_dim: DIM,
        scale: 0.7,
        layer,
    }
}

fn spec(capacity: usize) -> CacheSpec {
    CacheSpec {
        layers: 2,
        kv_heads: KV_HEADS,
        head_dim: DIM,
        capacity,
    }
}

/// Query, key and value rows for `n` positions.
fn qkv(n: usize) -> [Vec<f32>; 3] {
    [
        noise(n * HEADS * DIM, 1),
        noise(n * KV_HEADS * DIM, 2),
        noise(n * KV_HEADS * DIM, 3),
    ]
}

/// Attend for positions `range` of `data`.
fn attend(
    cpu: &mut CpuBackend,
    cache: CacheHandle,
    data: &[Vec<f32>; 3],
    range: core::ops::Range<usize>,
) -> Result<Vec<f32>, ContractError> {
    let rows = range.len();
    let part = |v: &'_ Vec<f32>, w: usize| v[range.start * w..range.end * w].to_vec();
    let (q, k, v) = (
        part(&data[0], HEADS * DIM),
        part(&data[1], KV_HEADS * DIM),
        part(&data[2], KV_HEADS * DIM),
    );
    let mut out = vec![7.0; q.len()];
    let result = cpu.dispatch(
        &attention_call(rows, 0),
        &[
            Operand::F32(&q),
            Operand::F32(&k),
            Operand::F32(&v),
            Operand::Cache(cache),
        ],
        Output::F32(&mut out),
    );
    if result.is_err() {
        assert!(out.iter().all(|&y| y == 7.0), "output touched on failure");
    }
    result.map(|()| out)
}

#[test]
fn attention_matches_a_hand_computed_case() {
    let mut cpu = CpuBackend::default();
    let cache = cpu
        .create_cache(CacheSpec {
            layers: 1,
            kv_heads: 1,
            head_dim: 1,
            capacity: 2,
        })
        .unwrap();
    // Two query heads share one key/value head.
    let call = KernelCall::Attention {
        rows: 2,
        heads: 2,
        kv_heads: 1,
        head_dim: 1,
        scale: 0.5,
        layer: 0,
    };
    let out = run(
        &mut cpu,
        call,
        &[
            Operand::F32(&[1.0, 5.0, 2.0, -2.0]),
            Operand::F32(&[1.0, 3.0]),
            Operand::F32(&[10.0, 20.0]),
            Operand::Cache(cache),
        ],
        4,
    );
    // Row 0 sees only itself. Row 1 scores are (1, 3) and (-1, -3).
    let p = 1.0 / (1.0 + (-2.0f32).exp());
    assert_close(&out, &[10.0, 10.0, 10.0 + 10.0 * p, 20.0 - 10.0 * p]);
}

#[test]
fn stepping_after_prefill_equals_one_uncached_run() {
    let mut cpu = CpuBackend::default();
    let data = qkv(6);
    let whole = cpu.create_cache(spec(6)).unwrap();
    let all = attend(&mut cpu, whole, &data, 0..6).unwrap();
    let cache = cpu.create_cache(spec(6)).unwrap();
    let mut pieces = attend(&mut cpu, cache, &data, 0..3).unwrap();
    pieces.extend(attend(&mut cpu, cache, &data, 3..5).unwrap());
    pieces.extend(attend(&mut cpu, cache, &data, 5..6).unwrap());
    assert_eq!(pieces, all);
}

#[test]
fn a_full_cache_refuses_and_keeps_its_contents() {
    let mut cpu = CpuBackend::default();
    let data = qkv(6);
    let whole = cpu.create_cache(spec(6)).unwrap();
    let all = attend(&mut cpu, whole, &data, 0..6).unwrap();
    let cache = cpu.create_cache(spec(5)).unwrap();
    attend(&mut cpu, cache, &data, 0..4).unwrap();
    assert_eq!(
        attend(&mut cpu, cache, &data, 4..6),
        Err(ContractError::CacheFull {
            capacity: 5,
            needed: 6
        })
    );
    // The refused rows left no trace.
    let next = attend(&mut cpu, cache, &data, 4..5).unwrap();
    assert_eq!(next, all[4 * HEADS * DIM..5 * HEADS * DIM]);
}

#[test]
fn truncating_undoes_rows_and_zero_resets() {
    let mut cpu = CpuBackend::default();
    let data = qkv(5);
    let cache = cpu.create_cache(spec(5)).unwrap();
    let first = attend(&mut cpu, cache, &data, 0..5).unwrap();
    cpu.truncate_cache(cache, 2).unwrap();
    let rest = attend(&mut cpu, cache, &data, 2..5).unwrap();
    assert_eq!(rest, first[2 * HEADS * DIM..]);
    cpu.truncate_cache(cache, 9).unwrap(); // longer than the cache: no effect
    cpu.truncate_cache(cache, 0).unwrap();
    assert_eq!(attend(&mut cpu, cache, &data, 0..5).unwrap(), first);
}

#[test]
fn layers_are_cached_separately() {
    let mut cpu = CpuBackend::default();
    let [q, k, v] = qkv(1);
    let cache = cpu.create_cache(spec(1)).unwrap();
    let operands = [
        Operand::F32(&q),
        Operand::F32(&k),
        Operand::F32(&v),
        Operand::Cache(cache),
    ];
    let first = run(&mut cpu, attention_call(1, 0), &operands, q.len());
    let second = run(&mut cpu, attention_call(1, 1), &operands, q.len());
    assert_eq!(first, second);
    let mut out = vec![0.0; q.len()];
    let error = cpu
        .dispatch(&attention_call(1, 2), &operands, Output::F32(&mut out))
        .unwrap_err();
    assert!(matches!(
        error,
        ContractError::Signature {
            operand: "layer",
            ..
        }
    ));
}

#[test]
fn a_nan_query_spoils_only_its_own_head() {
    let mut cpu = CpuBackend::default();
    let mut data = qkv(3);
    let cache = cpu.create_cache(spec(3)).unwrap();
    let clean = attend(&mut cpu, cache, &data, 0..3).unwrap();
    data[0][HEADS * DIM + DIM] = NAN; // row 1, head 1
    cpu.truncate_cache(cache, 0).unwrap();
    let out = attend(&mut cpu, cache, &data, 0..3).unwrap();
    for (i, (got, want)) in out.iter().zip(&clean).enumerate() {
        if i / DIM == HEADS + 1 {
            assert!(got.is_nan());
        } else {
            assert_eq!(got, want);
        }
    }
}

#[test]
fn wrong_handles_and_shapes_are_errors() {
    let mut cpu = CpuBackend::default();
    let [handle, _] = both(&mut cpu, 2, 3, &[0.0; 6]);
    let call = |input, encoding| KernelCall::Linear {
        rows: 1,
        input,
        output: 2,
        encoding,
        scale: 1.0,
    };
    let mut attempt = |call, x: &[f32], handle| {
        let mut out = [7.0; 2];
        let operands = [Operand::F32(x), Operand::Weight(handle)];
        let error = cpu
            .dispatch(&call, &operands, Output::F32(&mut out))
            .unwrap_err();
        assert_eq!(out, [7.0; 2]);
        error
    };
    assert_eq!(
        attempt(call(3, WeightEncoding::F32), &[0.0; 3], WeightHandle(9)),
        ContractError::UnknownHandle
    );
    for (call, x) in [
        (call(4, WeightEncoding::F32), &[0.0f32; 4][..]),
        (call(3, WeightEncoding::Bf16), &[0.0f32; 3][..]),
    ] {
        assert!(matches!(
            attempt(call, x, handle),
            ContractError::Signature {
                kernel: Kernel::Linear,
                operand: "weight",
                ..
            }
        ));
    }
    assert_eq!(
        cpu.truncate_cache(CacheHandle(0), 0),
        Err(ContractError::UnknownHandle)
    );
    let q8 = Weight {
        rows: 1,
        cols: 4,
        encoding: WeightEncoding::Q8,
        data: WeightBytes::Static(&[0; 4]),
        scales: WeightBytes::Static(&[0; 4]),
    };
    assert!(matches!(
        cpu.prepare_weight(q8),
        Err(ContractError::Unsupported { .. })
    ));
}

#[test]
fn capabilities_describe_the_scalar_float_back_end() {
    let cpu = CpuBackend::default();
    let caps = cpu.capabilities();
    assert!(cpu.probe() && caps.require_version(CONTRACT_VERSION).is_ok());
    assert_eq!(
        (caps.implementation, caps.device_class, caps.memory_bytes),
        ("scalar", BackendType::Cpu, None)
    );
    for kernel in Kernel::ALL {
        if kernel.takes_weight() {
            assert!(caps.supports(kernel, Some(WeightEncoding::F32)));
            assert!(caps.supports(kernel, Some(WeightEncoding::Bf16)));
            assert!(!caps.supports(kernel, Some(WeightEncoding::Q8)));
            assert!(!caps.supports(kernel, None));
        } else {
            assert!(caps.supports(kernel, None));
        }
    }
}

/// Runs each piece on its own thread and counts them.
struct Threads(Arc<AtomicUsize>);

impl Parallel for Threads {
    fn workers(&self) -> usize {
        3
    }

    fn run(&self, out: &mut [f32], piece: usize, task: &(dyn Fn(usize, &mut [f32]) + Sync)) {
        std::thread::scope(|scope| {
            for (i, chunk) in out.chunks_mut(piece).enumerate() {
                self.0.fetch_add(1, Ordering::Relaxed);
                scope.spawn(move || task(i * piece, chunk));
            }
        });
    }
}

#[test]
fn spreading_work_does_not_change_results() {
    let pieces = Arc::new(AtomicUsize::new(0));
    let mut inline = CpuBackend::default();
    let mut spread = CpuBackend::new(Box::new(Threads(Arc::clone(&pieces))));

    let (rows, input, output) = (5, 512, 1031);
    let x = noise(rows * input, 4);
    let bytes = WeightBytes::owned(f32_bytes(&noise(input * output, 5)));
    let call = KernelCall::Linear {
        rows,
        input,
        output,
        encoding: WeightEncoding::F32,
        scale: 1.0,
    };
    let [a, b] = [&mut inline, &mut spread].map(|cpu| {
        let weight = Weight::float(output, input, WeightEncoding::F32, bytes.clone());
        let w = Operand::Weight(cpu.prepare_weight(weight).unwrap());
        run(cpu, call, &[Operand::F32(&x), w], rows * output)
    });
    assert_eq!(a, b);
    assert_eq!(pieces.swap(0, Ordering::Relaxed), 3);

    let n = 160;
    let (heads, dim) = (4, 32);
    let call = KernelCall::Attention {
        rows: n,
        heads,
        kv_heads: 2,
        head_dim: dim,
        scale: 0.2,
        layer: 0,
    };
    let (q, k, v) = (
        noise(n * heads * dim, 6),
        noise(n * 2 * dim, 7),
        noise(n * 2 * dim, 8),
    );
    let [a, b] = [&mut inline, &mut spread].map(|cpu| {
        let cache = cpu
            .create_cache(CacheSpec {
                layers: 1,
                kv_heads: 2,
                head_dim: dim,
                capacity: n,
            })
            .unwrap();
        let operands = [
            Operand::F32(&q),
            Operand::F32(&k),
            Operand::F32(&v),
            Operand::Cache(cache),
        ];
        run(cpu, call, &operands, q.len())
    });
    assert_eq!(a, b);
    assert_eq!(pieces.load(Ordering::Relaxed), 3);

    // The default hook cuts the output the same way.
    let mut seen = vec![0.0; 7];
    Inline.run(&mut seen, 3, &|offset, piece| piece.fill(offset as f32));
    assert_eq!(seen, [0.0, 0.0, 0.0, 3.0, 3.0, 3.0, 6.0]);
}
