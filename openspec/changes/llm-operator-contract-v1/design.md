# Design

## Context

See proposal.md for motivation. State of the code on 2026-12-20:

- `onnx-rt::model_loader::CpuDecoderSession` runs Granite by walking an ONNX-style graph built by `granite.rs` with the general operator implementations; only `Gather` and `Gemm` are special-cased to read memory-mapped BF16 weights. It needs `std` (paths, `memmap2`). Measured on the pinned checkpoint: 2.5–4.4 tokens/s decode on 4 x86 vCPUs, release profile (`opt-level = "z"`).
- `compute::ComputeProvider` is a GPU device interface (allocate, copy, load kernel, launch) with `BackendType { Cpu, Cuda, Rocm, LevelZero, Metal }`. `onnx-rt` depends on `compute` only under the `gpu` feature, and on `arch/nvidia` under `cuda`.
- `fpga-accelerator-hal-v1` (0 tasks done) designs `ExecutionBackend` inside `onnx-rt::backend`: per-operator `can_run`/`dispatch`, static binding at session creation, ordered fallback, a `CpuBackend`.
- `onnx-rt` contains no SIMD code. The main `onnx-runtime` spec already carries x86-64 and ARM64 SIMD requirements for the general executor; they are unimplemented and are not addressed here.
- Weights reach the session through `WeightSource::tensor_view(name)`, which is not tied to files.

## Goals / Non-Goals

**Goals:**
- One contract, one trait, one conformance suite; the CPU is the first implementation and the golden model.
- NEON and RVV kernels that pass the suite under emulation.
- 8-bit and 4-bit weights used in place, end to end.
- A decoder session that no longer needs `std`, ready for M2.

**Non-Goals:**
- x86 AVX kernels (the development host stays scalar).
- Any accelerator back end, FPGA RTL, or GPU driver.
- Bare-metal boot, FP/SIMD context handling in the kernel, or runtime CPU feature detection (M2).
- Importing third-party quantized formats.
- Moving the general ONNX executor onto the boundary; only decoder sessions move.

## Decisions

### D1: The boundary lives in `compute`, and keeps the HAL's shape

The trait is `compute::ExecutionBackend`, with the method set already designed in `fpga-accelerator-hal-v1` (`name`, `probe`, capability query, `can_run`, dispatch, `estimated_ns`). It must sit in `compute` rather than `onnx-rt::backend`: `onnx-rt` depends on `arch/nvidia`, so a back end in an arch crate implementing a trait defined in `onnx-rt` would create a dependency cycle. `compute` is Layer 0 and has no dependencies. `onnx-rt` depends on `compute` unconditionally from now on.

`ComputeProvider` stays as it is, documented as the device-memory building block a GPU back end uses internally. `GpuBackend` enum dispatch is untouched. `BackendType` becomes `#[non_exhaustive]` and gains `Fpga`, `AddInAccelerator` and `Npu`.

`fpga-accelerator-hal-v1`'s artifacts are revised (task group 8) to take the trait from `compute` and to treat contract kernels as its operation descriptors; its Zynq board, AXI/DMA and QEMU-stub work is unaffected.

*Alternatives:* extend `ComputeProvider` with kernel methods (forces every GPU stub to grow LLM methods and keeps the GPU-shaped allocate/launch model on FPGAs — rejected); leave the trait in `onnx-rt` (cycle — rejected).

### D2: Kernel-level contract, not ONNX-operator level

The descriptor passed to `can_run`/dispatch is a `KernelCall` naming one of the contract kernels with its shapes, parameters and weight encoding. A decoder step is about ten distinct kernels; the equivalent ONNX graph is several times more nodes (`Reshape`, `Transpose`, `Split`, `Mul`, …) whose boundaries are meaningless to an accelerator. The contract is what RTL and driver authors implement, so it is stated at the granularity they work in.

Contract v1 kernels and what each replaces in the Granite graph:

| Kernel | Definition | Notes |
|---|---|---|
| `embed` | rows of `E` selected by token id, times a scalar | scalar is `embedding_multiplier` |
| `linear` | `Y = s·X·Wᵀ`, `X` `[n,in]` f32, `W` `[out,in]` encoded, `s` a scalar | no bias (Granite has none); encodings F32, BF16, Q8, Q4 |
| `rms_norm` | `x · w / sqrt(mean(x²)+ε)` per row | |
| `rope` | rotate pairs `(i, i+d/2)` by position angle | half-split layout; position offset is a parameter |
| `attention` | append K,V to cache; causal scaled dot-product; grouped-query sharing | scale is `attention_multiplier` |
| `gated_silu` | `silu(g) ⊙ u` | the projections around it are `linear` |
| `add_scaled` | `x + α·y` | α is `residual_multiplier` |
| `select` | arg-max, top-k over a logits row | exact; ties to lowest index |

Logits projection is `linear` on the last row with `s = 1/logits_scaling`; it is not a separate kernel. The interleaved RoPE layout used by other model families is a later contract version.

### D3: Handles for weights and cache

`prepare_weight(weight) -> WeightHandle` is called once per weight at session creation; kernel calls refer to handles. The attention cache is created by `create_cache(CacheSpec { layers, kv_heads, head_dim, capacity }) -> CacheHandle` and is owned by the back end that runs `attention`, so a GPU or FPGA can keep it on the device. `truncate_cache(handle, len)` resets it, and lets the runtime undo the layers a failed step had already extended. Activations are host `f32` buffers owned by the runtime (as in the HAL's tensor-ownership decision); a back end that keeps activations on-device between its own consecutive calls is an optimization left to that back end.

*As built (2026-12-25):* a weight carries `WeightBytes`, which shares ownership of the buffer or file mapping (`Arc`) instead of borrowing it. The CPU back end still reads the bytes in place without a copy. Borrowing would have put a lifetime on the trait and made an owned session that holds both the mapping and its back end self-referential. Consequently `DecoderSession` (D4) needs no lifetime parameter, and `WeightSource` gains a way to hand out shared bytes.

Consequence: all `attention` calls of a session bind to one back end. Binding enforces this.

### D4: Decoder plan replaces the graph walk for decoder sessions

`onnx-rt::llm` gains a `DecoderPlan`: a flat list of `KernelCall`s per layer built from `GraniteConfig`, plus the weight names each needs. `DecoderSession` binds a plan to an ordered back-end list and a weight source, and implements `DecoderStep`. It is `no_std + alloc`. `CpuDecoderSession` becomes a thin `std` wrapper that opens the directory and constructs `DecoderSession` with the CPU back end, so the container and its tests are untouched.

The Granite ONNX graph builder stays: it is still used by graph-level tests and remains the bridge to the GPU-resident Gemma-style path. Equivalence between the old graph walk and the plan is proven once on `granite-tiny` and the pinned checkpoint before the graph walk is removed from the session.

### D5: CPU back end and kernels live in `compute`

`compute::cpu` holds the scalar reference and, behind features, the vector kernels. Keeping them beside the contract means an FPGA or GPU author can depend on `compute` alone for the golden model. Threading is injected: the back end takes a `Parallel` hook (it cuts an output buffer into pieces and runs a closure on each, so no unsafe sharing is needed); `onnx-rt` supplies its existing thread pool, bare metal supplies its core dispatcher later, and the default runs inline.

Features on `compute`: `simd-neon`, `simd-rvv`, both off by default, each guarded by a `compile_error!` on the wrong architecture. Selection is at build time, as the proposal states.

- **NEON:** `core::arch::aarch64` intrinsics. BF16 weights are widened in-register (shift into the high half of an `f32`), so no expanded copy exists.
- **RVV:** *to be settled by a spike (task 5.1).* It is not established that the pinned nightly exposes usable RVV intrinsics; the fallback is hand-written vector-length-agnostic assembly via `core::arch::asm!`/`global_asm!` behind the same safe kernel signatures. Either way the code must be correct for any VLEN, which the two-VLEN emulation scenario checks.

*Caution:* kernel tuning details here (tile sizes, unroll factors, accumulation order) are to be measured, not assumed; the tolerance in the contract is what bounds accumulation-order differences.

### D6: Quantized encodings

Defined by this project, stored in ordinary safetensors files so the existing loader and sharding work:

- **Q8:** per output row, symmetric signed 8-bit; one `f32` scale per row; value `= scale[r] · q`.
- **Q4:** per block of 32 consecutive input columns within a row, symmetric signed 4-bit (two per byte, low nibble first); one `f16` scale per block; value `= scale[r,b] · q`. About 4.5 bits per weight.

A quantized weight `W` is stored as tensors `W.q` (bytes) and `W.scale`, and the directory's `smallaios_quant.json` lists every tensor's encoding, the source file digest and the tool version. Embedding and output-projection matrices are quantized like any other `linear` weight (`embed` decodes one row at a time); normalization weights stay floating point.

The converter is a host Rust tool, `tools/llm-quantize`, sharing the encode/decode functions with `compute` so the tool and the kernels cannot drift. Rounding is round-half-to-even on the scaled value; scales are the row or block maximum magnitude divided by the top code. No calibration data is used in v1.

*Alternatives:* importing GGUF block formats (third-party layout to track, and a second container parser — deferred, not excluded); asymmetric or learned quantization (better accuracy, needs calibration — later version).

### D7: Tolerances

Float encodings: `|got − ref| ≤ 1e-4 + 1e-4·|ref|` per element for `linear`, `rms_norm`, `rope`, `gated_silu`, `add_scaled`, `embed`; `attention` `2e-4 + 2e-4·|ref|` (softmax). Quantized `linear` uses the same bound against decode-then-multiply, since the encoding itself is exact. `select` is exact. These are starting values; task 1.5 confirms them against the independent implementation and task 4.4/5.4 against the vector kernels, and any change is a contract edit, not a test edit.

### D8: Conformance vectors

Generated by `tools/llm-fixtures/contract_vectors.py` from a fixed seed with NumPy (an implementation independent of the Rust reference), stored as one compact binary file per kernel under `compute/tests/vectors/v1/` with a manifest of SHA-256 digests. The harness is a library function in `compute` (`conformance::run(&mut dyn ExecutionBackend) -> Report`) so a back end crate, a bare-metal test binary or an FPGA bring-up image can all call it; vectors are embedded with `include_bytes!` behind a `conformance` feature to keep them out of production builds. Size budget for the whole set: under 2 MiB.

### D9: Emulated CI

Two matrix groups added to `ci/test-matrix.toml` with `ci = false`, run by a dedicated job that installs QEMU user-mode and cross linkers: `aarch64-unknown-linux-musl` with `simd-neon`, and a RISC-V Linux target with `simd-rvv` under `qemu-riscv64` at two VLENs. The job enforces a non-zero executed-vector count. It starts non-required, consistent with other non-default groups.

### D10: Demonstration model for quantization

The pinned `granite-4.0-350m` is the correctness target (reference answer under Q8, agreement figure under Q4). A larger dense Granite 4.0 checkpoint is used once to show a model beyond the full-precision budget loading under Q4; which one is chosen in task 6.6 after confirming its architecture is one the loader accepts. That choice does not affect any other task.

## Risks / Trade-offs

- **RVV in Rust is immature** → spike first (5.1); assembly fallback keeps the capability deliverable; RVV kernels are the last kernel group so NEON and quantization do not wait on them.
- **Emulation proves correctness, not speed** → the NEON benefit scenario needs a real AArch64 machine (the Orin under Linux, or any ARM host). That run needs the repository owner's hardware; it is the one task that cannot be completed in CI.
- **Contract too narrow for the next model family** → versioned contract; adding a kernel or RoPE layout is a version bump with new vectors, not a redesign.
- **4-bit accuracy without calibration may be poor on a 350M model** → spec only requires the figure to be reported for Q4; Q8 carries the hard requirement.
- **Changing `BackendType` and making `compute` a hard dependency touches GPU crates** → `#[non_exhaustive]` plus workspace-wide match audit in one task; CUDA tests must pass unchanged (spec scenario).
- **Two execution paths during migration** → equivalence test gates removal of the graph walk from the session; the window is one task group.
- **`opt-level = "z"` hides kernel gains** → benchmark records the profile; whether inference crates get a per-package `opt-level` override is raised with the owner in task 7.4 because it trades against the image-size budget.

## Migration Plan

1. Contract types, trait, scalar back end and vectors land; nothing uses them yet.
2. Decoder plan and session land beside the graph walk; equivalence proven; `CpuDecoderSession` switched; graph walk removed from the session.
3. NEON, quantization, RVV land independently behind features.
4. `fpga-accelerator-hal-v1` artifacts revised.

Each step is independently revertible; step 2 is the only one that changes a shipped path, and the M0 reference test guards it.

## Open Questions

- Per-package optimization level for inference crates (size budget vs speed): measured in 7.4, decided by the owner.
- Which larger checkpoint demonstrates Q4 (task 6.6).
