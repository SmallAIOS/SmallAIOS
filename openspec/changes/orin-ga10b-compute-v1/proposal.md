# Proposal

> **Stage: proposal only.** Milestone M3 of the LLM roadmap. Depends on `orin-baremetal-llm-cpu-v1` and `llm-operator-contract-v1`. The largest and least predictable milestone.

## Why

The project wants GPU-accelerated inference on the Orin without the Linux CUDA drivers. SmallAIOS's only Orin GPU path today is CUDA inside a container on L4T, and `arch/nvidia/src/tegra` targets the Jetson Nano's GM20B, not the Orin's GA10B. EwokOS (Apache-2.0) has publicly demonstrated that the GA10B can be brought up and used for LLM decoding with no Linux and no CUDA runtime, and documents the sequence; that makes a clean-room Rust driver a tractable, if large, piece of work.

## What Changes

- **A clean-room GA10B driver in `arch/nvidia`** for Tegra234, following the publicly documented bring-up order: power, clock and reset through the BPMP; secure firmware boot (ACR, PMU); FECS/GPCCS; golden context; compute channels; kernel launch.
- **Milestone ladder:** copy-engine blit (needs no compute firmware) → a `vectorAdd` compute kernel → the `llm-operator-contract-v1` kernels → Granite decoding on the GPU.
- **Firmware handling.** Retail Orins are fused to require NVIDIA's signed GPU firmware. The blobs are loaded at boot from the model/firmware image and are not committed to the repository; licensing follows the approach already recorded for the Jetson Nano GPU work.
- **GPU kernel images.** Kernels for the contract are compiled offline into a device image the driver uploads. Initially with NVIDIA's compiler on a build machine (NVIDIA software at build time, none at run time); an in-house path via `arch/nvidia/src/ptx.rs` is assessed as part of design.
- **Back end.** Exposed through the single boundary from `llm-operator-contract-v1`, passing its conformance vectors, with CPU fallback per kernel.

Explicitly not achievable on this hardware: running the GPU with no NVIDIA binaries at all. "No Linux, no CUDA runtime" is the target.

## Capabilities

### New Capabilities
- `tegra234-gpu-bringup`: GA10B power-up, secure firmware boot and context setup on bare metal.
- `tegra234-gpu-compute`: channel management, kernel image loading and launch.
- `gpu-firmware-provisioning`: how signed vendor firmware is supplied, verified and licensed without being committed.

### Modified Capabilities
<!-- none at proposal stage -->

## Relation to `orin-thermal-fan-v1`

That change owns the only client for the Orin's power controller (`kernel/src/tegra234/bpmp.rs`): one channel, one request at a time, 100 ms at most for each, never from an interrupt handler. GPU power, clocks and resets go through that client, not a second one. Each new clock, reset or power domain number must be added to its list of permitted requests on purpose. GPU work must also ask the work gate (`sched-types`) before each launch, so that heat can stop it, and one launch must stay well below the 30 seconds after which the board switches off.

## Impact

- **Code:** `arch/nvidia` (new `tegra234` module beside the existing T210 one), `arch/aarch64` (BPMP IPC, interrupts), `compute/`.
- **Design decisions needed from the project owner before design starts:** accepting signed vendor firmware as a runtime binary dependency in a clean-room project; accepting the vendor compiler in the build until an in-house path exists.
- **Clean-room rule:** EwokOS and other public sources inform the sequence and register-level behaviour; no source is copied. Sources whose licences exclude this project's tooling are not consulted.
- **Hardware:** extensive on-hardware sessions; a serial console and recovery path are prerequisites.
- **After this change:** a Blackhole or custom RISC-V back end reuses everything above the back-end boundary and none of this driver.
