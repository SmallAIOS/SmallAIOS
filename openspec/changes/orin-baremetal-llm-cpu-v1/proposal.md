# Proposal

> **Stage: proposal only.** Milestone M2 of the LLM roadmap. Depends on `unikernel-orin-bringup-v1` (IRQ path and timer), `granite-cpu-inference-v1`, `llm-api-translation-v1` and the NEON kernels of `llm-operator-contract-v1`.

## Why

The goal is an LLM running inside SmallAIOS as a unikernel on the Jetson Orin, not in a container on Linux. The first bare-metal step uses only the Orin's Cortex-A78AE cores: it involves no NVIDIA software at all, and it proves the pieces GPU work will need anyway — getting gigabytes of weights into memory without a filesystem driver stack, running the decoder with no standard library, and reaching the model over the unikernel's own network stack.

## What Changes

- **Weight delivery on bare metal.** Load a model image (weights, config, tokenizer) placed in memory by the UEFI loader as a ramdisk, with integrity checked before use; NVMe or SD-card loading is a later change. Today the only AArch64 block device is virtio-blk, which does not exist on hardware.
- **Loader without `std`.** The safetensors parser and graph builders read from a byte slice instead of memory-mapped files, so they work on a ramdisk.
- **Memory.** Page tracking and heap sized for multi-gigabyte models on the Orin (`large-memory`), with the model image mapped rather than copied.
- **Serving.** The chat endpoint served from the unikernel's HTTP stack, or a serial-console prompt as the first demonstration.
- **Acceptance.** Granite answers a prompt on Orin hardware booted through UEFI with no Linux present; tokens per second and memory recorded. The same image runs under `just run-jetson-kvm` for CI-adjacent testing.

## Capabilities

### New Capabilities
- `baremetal-model-image`: format, placement and integrity checking of a model image handed over at boot.
- `baremetal-llm-serving`: generating text on a bare-metal target with no container.

### Modified Capabilities
- `safetensors-loader`: loading from an in-memory image as well as from files.

## Relation to `orin-thermal-fan-v1`

The temperature is checked between operators. If no operator boundary is reached for 30 seconds, the timer interrupt switches the board off, and after a decision to stop, work has 10 seconds to end. So every operator on the Orin's CPU, matrix products over the largest weights included, must stay well below 10 seconds or call the work gate (`sched-types`) in between. Loading and checking the model image counts too. The longest gap between boundaries belongs in the acceptance record.

## Impact

- **Code:** `arch/aarch64` (UEFI hand-off of the image region), `kernel` (memory sizing), `onnx-rt/src/model_loader` (slice-backed source), unikernel entry point.
- **Hardware:** needs on-hardware sessions with the Orin.
- **NVIDIA software involved:** none.
