# Proposal

> Planned 2027-01-01 for v0.5.0. Planning only; no code exists yet. Everything here runs on a PC, in QEMU. The chip design that follows is `kr260-riscv-vector-v1`.

## Why

SmallAIOS is meant to run on many processors. Granite 350M answers on AArch64, on the Orin and in QEMU (`docs/benchmarks/granite-orin-bare-metal.md`). On RISC-V the kernel prints its start messages and halts (`arch/riscv64/src/lib.rs:110`). A KR260 is available for tests, and a RISC-V processor with a vector unit in its fabric is the next thing to prove. That makes sense only when the same kernel already gives the right answer on a PC, where a fault is cheap to find.

"Few changes to the kernel" was the first guess. It is wrong: heap, tick, visible faults, model loading and generation are all missing on RISC-V.

## What Changes

- **A RISC-V kernel that can carry work.** Faults are printed instead of repeating silently for ever. The floating-point and vector units are switched on by the kernel, not by luck of the firmware. Heap, clock and timer tick work. Addresses and clock rates come from the device tree.
- **The model as one block in memory.** An ordinary `tar` file with the model's files and their checksums, at an address given in the device tree. QEMU puts it there; on a board a loader does.
- **Shared answer code.** What `arch/aarch64/src/llm.rs` does for every processor moves to a shared crate and is used by both, not copied.
- **Scalar first.** The tiny test model in CI, then Granite 350M by hand, with the recorded question and the recorded tokens.
- **Then vectors (RVV).** The kernel uses the vector kernels of `llm-operator-contract-v1` and gives the same tokens at several vector lengths. It chooses at start, from the device tree, between all vector kernels, only the integer product, and none.
- **8-bit last.** Granite with 8-bit weights, if `llm-operator-contract-v1` delivers them. This change adds one thing that change does not plan: a product of 8-bit weights with 8-bit activations, which a vector unit without floating point (Zve32x) can do.

**Speed is not a result of this change.** An emulator's speed says nothing about a chip. No tokens per second from QEMU are claimed or compared.

## What is taken from `llm-operator-contract-v1`, and what is not

That change has 0 of 43 tasks done. Each kernel is written once, there.

| Piece | Owner |
|---|---|
| Contract types, scalar reference, conformance harness (groups 1, 2) | contract |
| RVV kernels for `f32` and BF16 (5.2, 5.3), conformance at two vector lengths (5.4) | contract |
| 8-bit weight format, converter, loading, 8-bit product with `f32` activations (6.1 to 6.7) | contract |
| Everything about the RISC-V kernel: faults, heap, tick, unit switch-on, model block, answer path | this change |
| Granite answering on the RISC-V kernel, in each of the three forms | this change |
| 8-bit weights times 8-bit activations: trial, contract addition, scalar and RVV form | this change |
| Choice at start of the vector kernels that run (the contract chooses only at build time) | this change |

The first question of contract task 5.1 is answered by the research for this plan: the pinned nightly has no RVV intrinsics, and inline assembly compiles and ran correctly in QEMU (see `design.md`, D6).

## Capabilities

### New Capabilities
- `riscv-baremetal-runtime`: what the RISC-V kernel provides before any work runs: visible faults, units switched on, heap, clock, tick, devices found through the device tree.
- `riscv-llm-generation`: a prompt answered on the RISC-V kernel from a model block in memory, scalar and with vectors, equal to the reference.
- `integer-linear-kernel`: the matrix product with 8-bit weights and 8-bit activations, exact in its integer part.

### Modified Capabilities
<!-- none: the contract's own capabilities are still deltas in llm-operator-contract-v1 -->

## For v0.5.0

| Part | Needs | In v0.5.0 |
|---|---|---|
| Groups 1 to 4: kernel, tiny model, Granite 350M, all scalar | nothing else | the goal of the release |
| Group 5: vectors | contract groups 1 and 2 and task 5.2 | if those land in time |
| Group 6: 8-bit | contract tasks 6.1, 6.3, 6.5, 6.6 and our trial | may move to a later release without holding this one |

## Impact

- **Code:** `arch/riscv64` (most of it), `kernel` (`fdt.rs`, `mem/phys.rs`, `sched/timer.rs`, a reader for the model block), `onnx-rt/src/llm` (shared answer code), `arch/aarch64/src/llm.rs` (uses it), `compute` (integer product, once the contract's `compute::cpu` exists).
- **Orin:** the move of shared code touches a path that works on hardware. Its QEMU tests must pass unchanged.
- **CI:** the RISC-V smoke test stays as it is; one new job answers with the tiny model.
- **Dependencies:** none new at run time. No model weights are committed.
- **Not in this change:** any board, any hardware design, several cores, page tables, network, speed.

## Size

No board visits. The unknowns are whether 8-bit activations keep the answer of a 350M model right, how long the real model takes in QEMU on RISC-V, and when the contract's kernels arrive. The software before the first answer is the largest part.
