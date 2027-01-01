# Proposal

> Milestone M2 of the LLM roadmap, planned in full on 2026-12-28. The owner's target is a demonstration on the Orin by 2026-12-31. Builds on `unikernel-orin-bringup-v1`, `orin-thermal-fan-v1`, `boot-splash-branding-v1` and the merged `granite-cpu-inference-v1` and `llm-api-translation-v1`.

## Why

The goal is an LLM running inside SmallAIOS as a unikernel on the Jetson Orin, not in a container on Linux. The first bare-metal step uses only the Orin's Cortex-A78AE cores: it involves no NVIDIA software at all, and it proves the pieces GPU work will need anyway — getting gigabytes of weights into memory without a filesystem driver stack, running the decoder with no standard library, and reaching the model over the unikernel's own network stack.

## What Changes

- **Weight delivery on bare metal.** The kernel reads the model's files from the USB stick into memory while UEFI is still running, and checks them before use; NVMe or SD-card loading is a later change. Today the only AArch64 block device is virtio-blk, which does not exist on hardware.
- **Loader without `std`.** The safetensors parser and graph builders read from a byte slice instead of memory-mapped files, so they work on files already in memory.
- **Memory.** The weights stay where UEFI put them and are never copied. The heap holds only activations and the key/value cache.
- **Speed.** A NEON kernel for the one operation that dominates, and then more CPU cores.
- **Serving.** A prompt from a file on the stick; the answer appears word by word on the serial port and on the screen. The chat endpoint over the network needs an Ethernet driver this kernel does not have, and is a later change.
- **Acceptance.** Granite answers a prompt on Orin hardware booted through UEFI with no Linux present; tokens per second and memory recorded. The same path runs in QEMU, with a tiny model in CI.

## Capabilities

### New Capabilities
- `baremetal-model-image`: format, placement and integrity checking of a model image handed over at boot.
- `baremetal-llm-generation`: generating text on a bare-metal target with no container, within the board's temperature rules.

### Modified Capabilities
- `safetensors-loader`: loading from an in-memory image as well as from files.

## Relation to `orin-thermal-fan-v1`

The temperature is checked between operators. If no operator boundary is reached for 30 seconds, the timer interrupt switches the board off, and after a decision to stop, work has 10 seconds to end. So every operator on the Orin's CPU, matrix products over the largest weights included, must stay well below 10 seconds or call the work gate (`sched-types`) in between. Loading and checking the model image counts too. The longest gap between boundaries belongs in the acceptance record.

## Impact

- **Code:** `arch/aarch64` (reading files through UEFI, showing the answer, starting cores), `kernel` (text area on the screen), `onnx-rt/src/model_loader` (slice-backed source), unikernel entry point.
- **Hardware:** needs on-hardware sessions with the Orin.
- **NVIDIA software involved:** none.
