# Proposal

> Milestone M3 of the LLM roadmap. Planning only; no code exists yet. Research: `research.md`. Constants and where they come from: `sources.md`.

## Why

The goal is Granite answering on the Orin's GPU with SmallAIOS on the bare board: no Linux and no CUDA runtime. Today the only Orin GPU path is CUDA inside a container on L4T, and `arch/nvidia/src/tegra` is stub code for the Jetson Nano's older GPU.

Two public projects report GPU compute on this chip after UEFI without Linux: EwokOS (Apache-2.0; Orin Nano, and an Orin NX 16 GB on firmware 36.4.4) and SLM-OS (MIT; Orin Nano on our firmware, 36.4.7). Nobody reports our exact pair, the NX 16 GB on 36.4.7. A clean-room Rust driver is a large but tractable piece of work.

## What Changes

- **A new `tegra234` module in `arch/nvidia`** for the Orin's GPU (GA10B). The old Jetson Nano module reports success without doing the work and is not extended.
- **A ladder of numbered steps,** 0 to 12, from "look, touch nothing" to Granite decoding. One boot image holds all steps written so far. A text file on the USB stick says how far to go; without it the GPU is not touched.
- **The power controller client learns GPU requests:** switching the GPU's power domain on, and a short list of clock numbers. Switching it off is not on the list.
- **A mapper for the GPU's 16 MB register window.** The present one adds one 4 KiB page per boot, which the fan's speed signal already uses.
- **Firmware from the owner's stick.** Retail Orins run GPU compute only with NVIDIA's signed firmware. The kernel reads 11 files before it leaves UEFI and uses them only if each matches a SHA-256 value built into the kernel.
- **Own GPU kernels, written in Rust.** Our pinned Rust compiler turns them into PTX, NVIDIA's intermediate language. NVIDIA's closed assembler `ptxas` turns that into machine code on the build PC; it is the only vendor tool in the build. `nvcc` is the fallback if a kernel cannot be written in Rust.
- **Work gate and temperature rules apply** to every launch, as for the CPU.

Not achievable on this hardware: GPU compute with no NVIDIA binaries at all. "No Linux, no CUDA runtime" is the target.

### Corrections to the first version of this proposal

| It said | Now |
|---|---|
| Depends on `orin-baremetal-llm-cpu-v1` and `llm-operator-contract-v1` | Steps 1 to 3 need neither, apart from the file reading that already exists. Steps 4 to 10 need no CPU generation. Step 11 needs the tokenizer and prompt path of the first. The operator contract is needed for neither; its boundary is adopted when it exists |
| The copy engine needs no compute firmware | It needs no FECS, GPCCS or PMU firmware, but probably still the signed loader (ACR). Neither project shows it without. The copy test therefore comes after the loader |
| `ptx.rs` may become an in-house kernel compiler | It contains no compiler and is not needed: `rustc` writes the PTX. An open replacement for `ptxas` is a later goal |

## Capabilities

### New Capabilities
- `tegra234-gpu-bringup`: finding, powering and identifying the GPU, starting its signed firmware, and stopping safely at every step.
- `tegra234-gpu-compute`: GPU memory, channels, kernel images, launches, and Granite on the GPU.
- `gpu-firmware-provisioning`: how the signed firmware and compiled kernels are supplied, checked and licensed without being committed.

### Modified Capabilities
<!-- none: `orin-bpmp-client` is still a delta in `orin-thermal-fan-v1`; the new requests are specified here -->

## Decisions of the owner, 2026-12-28

| Decision | Status |
|---|---|
| NVIDIA's signed firmware may run on the GPU "to start". The owner supplies it from their own L4T package; we check hashes; it is never committed or shipped | Accepted |
| This GPU path is not used beside any more critical system. Flight control is one example, not the limit | Confirmed |
| NVIDIA's compiler tools at build time, for our own kernel source only | Accepted. The long-term goal is pure Rust, so the plan starts with Rust and uses `ptxas` alone; `nvcc` is the fallback |
| Power supply | 19 V, 2.34 A, about 44 W for the whole board. A limit from step 9 on |
| SmallAIOS itself on the bare board is what the owner wants to see | Stated. The Linux container demonstration has not been accepted and is not part of this change |

## Impact

- **Code:** `kernel/src/tegra234/bpmp.rs` (requests), `arch/nvidia` (new module), `arch/aarch64` (mapper, cache maintenance, file loading, step runner), `scripts/`, `ci/test-matrix.toml`.
- **`orin-thermal-fan-v1`** owns the only client for the power controller. The GPU borrows that client; there is no second one. No launch may delay the temperature check.
- **`tegra-smmu-isolation-v1`** says the system MMU can contain the GPU and gives it stream ID 7. Both are wrong: the GPU's device tree node has no `iommus` entry, and ID 7 belongs to a camera unit. That change needs its own correction.
- **Isolation:** nothing but the GPU's own page tables limits what it writes. Together with closed firmware, this is why the exclusion above exists.
- **Clean-room rule:** facts and sequences come from public sources, each recorded in `sources.md`. No GPL text or code is copied. Sources whose hosts exclude AI tools are not consulted.
- **After this change:** replace `ptxas` with an open assembler, so that the build has no closed tool. Mesa's compiler for NVIDIA GPUs (NAK) is written in Rust; its terms and whether it supports this GPU are unchecked, and its host excludes our tooling. The signed firmware stays needed either way.
- **Hardware:** many attended board runs. A person who can cut the power is present at each.
- **Non-goals:** Linux container demonstration; unattended GPU use; GPU power-off or suspend; graphics; several programs sharing the GPU; use in any product.
