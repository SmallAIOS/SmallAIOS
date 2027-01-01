# Proposal

> Milestone M1 of the LLM roadmap. M0 (`granite-cpu-inference-v1` + `llm-api-translation-v1`) was demonstrated on 2026-12-20; design, specs and tasks were written the same day.

## Why

After M0, a Granite-class model runs on CPU through a scalar executor. Every later step — the Orin's own GPU without the Linux CUDA stack, a Tenstorrent Blackhole card, an FPGA accelerator, a custom RISC-V processor — needs the same small set of numerical kernels, and today there is no single place to plug them in: `compute::ComputeProvider` has a GPU-only `BackendType` (Cpu, Cuda, Rocm, LevelZero, Metal), while `fpga-accelerator-hal-v1` proposes a separate `ExecutionBackend` trait. If both land as written, an FPGA back end will not be reachable from the LLM path.

Defining the kernel list once, with a CPU reference implementation, makes each accelerator an implementation of a contract rather than a fork of the runtime, and gives the FPGA and RISC-V work a concrete specification and a golden model.

## What Changes

- **An LLM operator contract:** the short list of kernels a decoder step needs (weight-matrix × vector in stored precision including quantized forms, RMS normalization, rotary embedding, grouped-query attention against a cache, SwiGLU, logits projection, arg-max / top-k), each with defined inputs, outputs, numeric tolerance and a conformance test vector set.
- **One back-end boundary.** Reconcile `ComputeProvider` and the proposed `ExecutionBackend` into a single trait that a CPU, GPU, PCIe accelerator or memory-mapped FPGA accelerator can implement; extend `BackendType` beyond GPU vendors. `fpga-accelerator-hal-v1` is updated to use it instead of introducing a second trait.
- **CPU reference back end with SIMD.** NEON (AArch64) and RISC-V vector (RVV) implementations of the contract kernels alongside the portable scalar ones, selected at build time, each passing the same conformance vectors. `onnx-rt` has no SIMD today.
- **Weights kept quantized end to end.** A 4-bit (and 8-bit) weight format with matching matrix-vector kernels, so models beyond roughly 1–2 billion parameters fit in the Orin's shared memory.
- **A conformance harness** any back end runs to claim support, runnable under QEMU for AArch64 and RISC-V in CI.

## Capabilities

### New Capabilities
- `llm-operator-contract`: the kernel list, numeric contracts and conformance vectors for decoder inference.
- `compute-backend-boundary`: the single trait and capability-discovery mechanism accelerators implement.
- `cpu-simd-kernels`: NEON and RVV implementations of the contract kernels.
- `quantized-weight-inference`: low-bit weight storage and kernels.

### Modified Capabilities
- `onnx-runtime`: decoder sessions dispatch contract kernels through the back-end boundary.

## Impact

- **Code:** `compute/`, `onnx-rt/` (kernel dispatch, new SIMD modules), `arch/aarch64`, `arch/riscv64` (feature detection).
- **Other changes:** `fpga-accelerator-hal-v1` (trait reconciliation), `fpga-custom-npu-v1` (the contract becomes its RTL specification; the CPU back end its golden model). `fpga-dpu-backend-v1` is unaffected and remains relevant to vision models only.
- **Consumers:** `orin-baremetal-llm-cpu-v1` (NEON), `orin-ga10b-compute-v1`, and future Blackhole and custom-RISC-V back ends.
- **Dependencies:** none new at run time. CI gains QEMU user-mode runs for AArch64 and RISC-V.
- **Not in this change:** x86 SIMD kernels, the FPGA/GPU back ends themselves, and bare-metal bring-up (M2).
