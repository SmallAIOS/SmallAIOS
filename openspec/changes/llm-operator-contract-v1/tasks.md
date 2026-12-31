# Tasks

## 1. Contract and boundary types

- [x] 1.1 Add `compute::contract`: contract version, `KernelCall` for the eight kernels, `WeightEncoding`, shape/parameter types, error type; unit-test signature validation (shape mismatch names kernel and operand)
- [x] 1.2 Add `compute::ExecutionBackend` (name, probe, capabilities, `can_run`, `prepare_weight`, `create_cache`, dispatch, `estimated_ns`) and the capability report; verify it is object-safe with a compile test and builds for `aarch64-unknown-none` and `riscv64gc-unknown-none-elf`
- [x] 1.3 Make `BackendType` `#[non_exhaustive]` with `Fpga`, `AddInAccelerator`, `Npu`; audit every match in the workspace; verify `just clippy` passes and `just test-group gpu-models` still passes
- [x] 1.4 Document `ComputeProvider` as the GPU device building block beneath the boundary in the crate docs; write `docs/llm-operator-contract.md` with the kernel table, signatures and tolerances
- [x] 1.5 Write `tools/llm-fixtures/contract_vectors.py` (seeded NumPy generator) and generate `compute/tests/vectors/v1/` with a digest manifest; verify a second run reproduces every file bit for bit and the set is under 2 MiB

## 2. Scalar reference back end

- [x] 2.1 Implement scalar `embed`, `linear` (F32, BF16), `rms_norm`, `rope`, `gated_silu`, `add_scaled`, `select` in `compute::cpu` (`no_std`), each with unit tests on hand-computed cases including non-finite inputs and arg-max ties
- [x] 2.2 Implement scalar `attention` with a bounded cache (append, causal mask, grouped-query sharing, reset, capacity error leaves cache unchanged); unit-test step-after-prefill equals uncached last row
- [x] 2.3 Implement `CpuBackend` (`ExecutionBackend`) with the injected `Parallel` hook and borrowed weight handles; unit-test capability report and inline execution
- [x] 2.4 Implement `compute::conformance::run` behind a `conformance` feature and the report type; verify the scalar back end passes every vector, and that a deliberately perturbed kernel fails naming kernel, vector and worst deviation
- [x] 2.5 Add a `compute` conformance group to `ci/test-matrix.toml` with a test floor; verify `python3 scripts/test_matrix.py --verify` and `just test-group <name>`

## 3. Decoder plan and session

- [ ] 3.1 Implement `DecoderPlan` for both supported Granite classes from `GraniteConfig`; unit-test that the plan for the pinned checkpoint's config contains only contract kernels and the expected weight names (using the checked-in `tensors.json`)
- [ ] 3.2 Implement `DecoderSession` (`no_std + alloc`): static binding with ordered fallback, weight preparation once, single-back-end rule for `attention`, runtime fallback with a counter, cache untouched on a failed step; unit-test each with a mock back end
- [ ] 3.3 Prove equivalence: plan-based logits vs the existing graph walk on `granite-tiny` across prefill and several steps, within contract tolerance
- [ ] 3.4 Switch `CpuDecoderSession` to wrap `DecoderSession`; verify `just test-group safetensors`, the container's safetensors tests, and the four `granite_checkpoint` tests on the pinned checkpoint (reference answer unchanged, worst logit delta within 0.05)
- [ ] 3.5 Remove the graph-walk execution from the session, keep the graph builder; verify `onnx-rt` builds for `aarch64-unknown-none` with the decoder session included and no `std` item in its dependency path
- [ ] 3.6 Update `docs/safetensors-integration.md` and record scalar tokens/s before and after in `docs/benchmarks/granite-cpu-m0.md`

## 4. NEON kernels

- [ ] 4.1 Add the `simd-neon` feature with the wrong-architecture compile error; verify the error message on an x86 build and that default builds are unchanged in size
- [ ] 4.2 Implement NEON `linear` for F32 and BF16 (in-register widening), with tail handling for non-multiple lengths
- [ ] 4.3 Implement NEON `rms_norm`, `rope`, `gated_silu`, `add_scaled` and the attention score and mixing loops
- [ ] 4.4 Add the emulated AArch64 conformance group and CI job (QEMU user-mode, non-zero vector count enforced); verify every vector passes and that the capability report says NEON
- [ ] 4.5 Verify the NEON build for `aarch64-unknown-none` succeeds

## 5. RISC-V vector kernels

- [ ] 5.1 Spike: determine whether the pinned nightly gives usable RVV intrinsics or whether assembly is needed; record the finding and the chosen route in `docs/llm-operator-contract.md`
- [ ] 5.2 Add the `simd-rvv` feature with the wrong-architecture compile error; implement vector-length-agnostic `linear` (F32, BF16)
- [ ] 5.3 Implement RVV `rms_norm`, `rope`, `gated_silu`, `add_scaled` and the attention loops
- [ ] 5.4 Add the emulated RISC-V conformance group and CI job at two vector lengths; verify every vector passes at both
- [ ] 5.5 Verify the RVV build for `riscv64gc-unknown-none-elf` succeeds

## 6. Quantized weights

- [ ] 6.1 Implement Q8 and Q4 encode/decode in `compute` with the documented layout and rounding; unit-test round trips, bit-identical decode, and malformed-input errors
- [ ] 6.2 Add quantized vectors to the generator and vector set (contract documentation updated); verify regeneration is reproducible
- [ ] 6.3 Implement scalar quantized `linear` and quantized `embed` operating on encoded bytes; verify conformance and decode-then-multiply agreement
- [ ] 6.4 Implement NEON quantized `linear` (and RVV if group 5 is complete); verify conformance under emulation
- [ ] 6.5 Implement `tools/llm-quantize` (host tool sharing the encode functions) writing `W.q`, `W.scale` and `smallaios_quant.json`; verify byte-identical output on two runs and classify the tool in `ci/test-matrix.toml`
- [ ] 6.6 Load quantized directories through the session and the container, with the memory budget evaluated on encoded size and a clear error when no back end supports the encoding; test with a quantized `granite-tiny`
- [ ] 6.7 On the pinned checkpoint: verify Q8 gives the reference answer; measure Q4 top-token agreement on the fixture prompts and peak resident memory against encoded size (within 10%); choose and run one larger dense Granite checkpoint under Q4
- [ ] 6.8 Write `docs/benchmarks/granite-quantized.md` with the figures from 6.7 and document the format and tool in `docs/llm-operator-contract.md`

## 7. Measurement

- [ ] 7.1 Add a decode benchmark entry point that reports kernel family, threads, build profile and tokens/s for a model directory
- [ ] 7.2 Record scalar vs NEON tokens/s for the pinned checkpoint on one AArch64 machine in `docs/benchmarks/` (needs the owner's ARM hardware)
- [ ] 7.3 Record time per kernel for one decode step to show where time goes after NEON
- [ ] 7.4 Measure tokens/s and container image size with a per-package optimization override for `compute` and `onnx-rt`, and present the trade-off to the owner for a decision

## 8. Reconcile the FPGA HAL change

- [ ] 8.1 Revise `fpga-accelerator-hal-v1` proposal, design, specs and tasks so `ExecutionBackend` comes from `compute` and its operation descriptor is the contract's `KernelCall`; verify `openspec validate fpga-accelerator-hal-v1`
- [ ] 8.2 Update `fpga-custom-npu-v1` to cite the contract as its RTL specification and the CPU back end as its golden model; verify it validates
- [ ] 8.3 Update `docs/architecture.md` (dependency of `onnx-rt` on `compute`, back-end boundary) and `CLAUDE.md` feature-flag and roadmap sections; verify `just arch-check` and the cyclic-dependency check pass

## 9. Integration checks

- [ ] 9.1 Run `just test`, `just test-all`, `just clippy`, `just fmt-check`, kernel builds for all three bare-metal targets, and the image-size check; all pass
- [ ] 9.2 Run the container end to end with the pinned checkpoint (non-streaming and streaming) and with its Q8 form; responses match the reference answer

## Workflow follow-up

- Verify and archive the change after review.
- `orin-baremetal-llm-cpu-v1` (M2) starts from the `no_std` decoder session and the NEON kernels.
