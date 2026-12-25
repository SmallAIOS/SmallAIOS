// Copyright 2026 SmallAIOS Contributors
// SPDX-License-Identifier: Apache-2.0

//! The CPU execution back end.
//!
//! [`CpuBackend`] implements [`ExecutionBackend`] with the scalar
//! reference kernels. Weights are read where they lie, in their stored
//! precision. How work is spread over cores is supplied by the caller
//! as a [`Parallel`] hook, because threads exist only under an
//! operating system; the default runs everything on the calling core.

mod scalar;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use crate::backend::{CacheHandle, CacheSpec, Capabilities, ExecutionBackend, WeightHandle};
use crate::contract::{
    check_weight_operand, validate, ContractError, Kernel, KernelCall, Operand, Output, Weight,
    WeightEncoding, CONTRACT_VERSION,
};
use crate::BackendType;
use scalar::{Attention, FloatWeight};

/// Multiply-adds below which a call stays on the calling core.
const PARALLEL_THRESHOLD: usize = 1 << 20;

const FLOAT: &[WeightEncoding] = &[WeightEncoding::F32, WeightEncoding::Bf16];

const KERNELS: &[(Kernel, &[WeightEncoding])] = &[
    (Kernel::Embed, FLOAT),
    (Kernel::Linear, FLOAT),
    (Kernel::RmsNorm, FLOAT),
    (Kernel::Rope, &[]),
    (Kernel::Attention, &[]),
    (Kernel::GatedSilu, &[]),
    (Kernel::AddScaled, &[]),
    (Kernel::Select, &[]),
];

/// Runs independent pieces of one kernel, possibly at the same time.
pub trait Parallel: Send {
    /// How many pieces are worth making.
    fn workers(&self) -> usize;

    /// Cut `out` into pieces of `piece` elements (the last may be
    /// shorter) and call `task(offset, piece)` once for each, where
    /// `offset` is the index of its first element. Returns when all
    /// are done.
    fn run(&self, out: &mut [f32], piece: usize, task: &(dyn Fn(usize, &mut [f32]) + Sync));
}

/// Runs everything on the calling core.
#[derive(Debug, Clone, Copy, Default)]
pub struct Inline;

impl Parallel for Inline {
    fn workers(&self) -> usize {
        1
    }

    fn run(&self, out: &mut [f32], piece: usize, task: &(dyn Fn(usize, &mut [f32]) + Sync)) {
        for (i, chunk) in out.chunks_mut(piece).enumerate() {
            task(i * piece, chunk);
        }
    }
}

#[derive(Default)]
struct LayerCache {
    /// `[positions, kv_heads, head_dim]`, row-major.
    keys: Vec<f32>,
    values: Vec<f32>,
}

struct KvCache {
    spec: CacheSpec,
    layers: Vec<LayerCache>,
}

/// Runs contract kernels on the CPU.
pub struct CpuBackend {
    weights: Vec<Weight>,
    caches: Vec<KvCache>,
    parallel: Box<dyn Parallel>,
}

impl Default for CpuBackend {
    fn default() -> Self {
        Self::new(Box::new(Inline))
    }
}

impl CpuBackend {
    /// A back end that spreads large calls with `parallel`.
    pub fn new(parallel: Box<dyn Parallel>) -> Self {
        CpuBackend {
            weights: Vec::new(),
            caches: Vec::new(),
            parallel,
        }
    }

    fn cache_mut(&mut self, handle: CacheHandle) -> Result<&mut KvCache, ContractError> {
        self.caches
            .get_mut(handle.0 as usize)
            .ok_or(ContractError::UnknownHandle)
    }

    /// The weight operand, checked against the call.
    fn weight(
        &self,
        call: &KernelCall,
        operand: &Operand<'_>,
    ) -> Result<FloatWeight<'_>, ContractError> {
        let unsupported = ContractError::Unsupported {
            kernel: call.kernel(),
            encoding: call.encoding(),
        };
        let Operand::Weight(handle) = operand else {
            return Err(unsupported);
        };
        let weight = self
            .weights
            .get(handle.0 as usize)
            .ok_or(ContractError::UnknownHandle)?;
        check_weight_operand(call, weight)?;
        FloatWeight::new(weight).ok_or(unsupported)
    }

    /// Run `task` over `out` in pieces that are multiples of `unit`
    /// elements, on several cores if `work` multiply-adds justify it.
    fn spread(
        &self,
        out: &mut [f32],
        unit: usize,
        work: usize,
        task: &(dyn Fn(usize, &mut [f32]) + Sync),
    ) {
        let workers = self.parallel.workers().max(1);
        if workers == 1 || work < PARALLEL_THRESHOLD {
            return task(0, out);
        }
        let piece = (out.len() / unit).div_ceil(workers) * unit;
        self.parallel.run(out, piece, task);
    }

    /// Append the new rows to the layer's cache, then attend over it.
    fn attention(
        &mut self,
        call: &KernelCall,
        (query, key, value): (&[f32], &[f32], &[f32]),
        cache: CacheHandle,
        out: &mut [f32],
    ) -> Result<(), ContractError> {
        let KernelCall::Attention {
            rows,
            heads,
            kv_heads,
            head_dim,
            scale,
            layer,
        } = *call
        else {
            return Err(ContractError::UnknownHandle);
        };
        let wrong = |operand, detail: &str| ContractError::Signature {
            kernel: Kernel::Attention,
            operand,
            detail: String::from(detail),
        };
        let cache_index = cache.0 as usize;
        let cache = self.cache_mut(cache)?;
        let spec = cache.spec;
        if (kv_heads, head_dim) != (spec.kv_heads, spec.head_dim) {
            return Err(wrong("cache", "created for another head shape"));
        }
        let state = cache
            .layers
            .get_mut(layer)
            .ok_or_else(|| wrong("layer", "outside the cache"))?;
        let past = state.keys.len() / (kv_heads * head_dim);
        let needed = past.saturating_add(rows);
        if needed > spec.capacity {
            return Err(ContractError::CacheFull {
                capacity: spec.capacity,
                needed,
            });
        }
        // Reserve both before extending either: after this point nothing
        // can fail, so a refused call leaves the cache as it was.
        for (store, new) in [(&mut state.keys, key), (&mut state.values, value)] {
            store
                .try_reserve(new.len())
                .map_err(|_| ContractError::OutOfMemory)?;
        }
        state.keys.extend_from_slice(key);
        state.values.extend_from_slice(value);

        let state = &self.caches[cache_index].layers[layer];
        let a = Attention {
            query,
            keys: &state.keys,
            values: &state.values,
            past,
            heads,
            kv_heads,
            head_dim,
            scale,
        };
        let work = query.len().saturating_mul(2 * needed);
        self.spread(out, head_dim, work, &|first, piece| {
            scalar::attention(&a, first / head_dim, piece);
        });
        Ok(())
    }
}

impl ExecutionBackend for CpuBackend {
    fn name(&self) -> &str {
        "cpu"
    }

    fn probe(&self) -> bool {
        true
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            contract_version: CONTRACT_VERSION,
            device: String::from("CPU"),
            device_class: BackendType::Cpu,
            implementation: "scalar",
            memory_bytes: None,
            kernels: KERNELS,
        }
    }

    fn prepare_weight(&mut self, weight: Weight) -> Result<WeightHandle, ContractError> {
        weight.check()?;
        if FloatWeight::new(&weight).is_none() {
            return Err(ContractError::Unsupported {
                kernel: Kernel::Linear,
                encoding: Some(weight.encoding),
            });
        }
        let handle = u32::try_from(self.weights.len()).map_err(|_| ContractError::OutOfMemory)?;
        self.weights.push(weight);
        Ok(WeightHandle(handle))
    }

    fn create_cache(&mut self, spec: CacheSpec) -> Result<CacheHandle, ContractError> {
        let handle = u32::try_from(self.caches.len()).map_err(|_| ContractError::OutOfMemory)?;
        let mut layers = Vec::new();
        layers
            .try_reserve_exact(spec.layers)
            .map_err(|_| ContractError::OutOfMemory)?;
        layers.resize_with(spec.layers, LayerCache::default);
        self.caches.push(KvCache { spec, layers });
        Ok(CacheHandle(handle))
    }

    fn truncate_cache(&mut self, cache: CacheHandle, len: usize) -> Result<(), ContractError> {
        let cache = self.cache_mut(cache)?;
        let keep = len.saturating_mul(cache.spec.kv_heads * cache.spec.head_dim);
        for layer in &mut cache.layers {
            layer.keys.truncate(keep);
            layer.values.truncate(keep);
        }
        Ok(())
    }

    fn dispatch(
        &mut self,
        call: &KernelCall,
        operands: &[Operand<'_>],
        output: Output<'_>,
    ) -> Result<(), ContractError> {
        validate(call, operands, &output)?;
        match (*call, operands, output) {
            (KernelCall::Embed { scale, .. }, [Operand::Tokens(ids), table], Output::F32(out)) => {
                scalar::embed(ids, self.weight(call, table)?, scale, out);
            }
            (
                KernelCall::Linear {
                    input,
                    output,
                    scale,
                    ..
                },
                [Operand::F32(x), weight],
                Output::F32(out),
            ) => {
                let w = self.weight(call, weight)?;
                let work = out.len().saturating_mul(input);
                self.spread(out, 1, work, &|first, piece| {
                    scalar::linear(x, w, output, scale, first, piece);
                });
            }
            (KernelCall::RmsNorm { epsilon, .. }, [Operand::F32(x), weight], Output::F32(out)) => {
                scalar::rms_norm(x, self.weight(call, weight)?, epsilon, out)
            }
            (
                KernelCall::Rope {
                    heads,
                    head_dim,
                    theta,
                    position,
                    ..
                },
                [Operand::F32(x)],
                Output::F32(out),
            ) => scalar::rope(x, heads, head_dim, theta, position, out),
            (
                KernelCall::Attention { .. },
                [Operand::F32(q), Operand::F32(k), Operand::F32(v), Operand::Cache(cache)],
                Output::F32(out),
            ) => self.attention(call, (q, k, v), *cache, out)?,
            (
                KernelCall::GatedSilu { .. },
                [Operand::F32(gate), Operand::F32(up)],
                Output::F32(out),
            ) => scalar::gated_silu(gate, up, out),
            (
                KernelCall::AddScaled { alpha, .. },
                [Operand::F32(x), Operand::F32(y)],
                Output::F32(out),
            ) => scalar::add_scaled(x, y, alpha, out),
            (KernelCall::Select { .. }, [Operand::F32(logits)], Output::Indices(out)) => {
                scalar::select(logits, out);
            }
            // `validate` accepts no other combination.
            _ => {
                return Err(ContractError::Unsupported {
                    kernel: call.kernel(),
                    encoding: call.encoding(),
                })
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
