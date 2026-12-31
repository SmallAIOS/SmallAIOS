# SmallAIOS

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/logo-dark.svg">
  <img src="assets/brand/logo-light.svg" alt="SmallAIOS" height="100">
</picture>

**A minimal, secure, Rust-based operating system kernel purpose-built for AI inference workloads.**

[![CI](https://github.com/SmallAIOS/SmallAIOS/actions/workflows/ci.yml/badge.svg)](https://github.com/SmallAIOS/SmallAIOS/actions/workflows/ci.yml)
[![codecov](https://codecov.io/gh/SmallAIOS/SmallAIOS/branch/main/graph/badge.svg)](https://codecov.io/gh/SmallAIOS/SmallAIOS)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

SmallAIOS is a prototype of an operating system for one job: answering requests with an AI model.
It is written from scratch in `#![no_std]` Rust, without C libraries for inference or cryptography
(the optional NVIDIA path uses NVIDIA's CUDA libraries).
Today the part that does this job is a container on Linux. Bare-metal kernels boot on AArch64 and RISC-V, but do not serve a model yet.

## What runs today

Words used in this file: **works** — a program that you can run today uses it. **Library only** — the
code and its tests exist, but no such program uses it. **Planned** — not on the `develop` branch.

| Part | State | What it does today |
|------|-------|--------------------|
| Container (x86-64 and ARM64 Linux) | works | Loads ONNX models and answers over HTTP: `/v1/inference`, `/v1/chat/completions`, `/v1/messages` |
| IBM Granite language model on the CPU | works, own build only | Container feature `safetensors`, which no published image contains; [measured](docs/benchmarks/granite-cpu-m0.md) with `granite-4.0-350m` |
| NVIDIA GPU | works | Container feature `cuda`, through NVIDIA's CUDA libraries; validated on Jetson Orin NX |
| Audit log export | works, own build only | Container feature `audit-export`, which no published image contains; to an immudb server over TLS 1.3 |
| AArch64 kernel in QEMU | works | Boots, sets up memory and interrupts, then runs a 1000 Hz timer tick; no inference |
| RISC-V kernel in QEMU | works | Boots, prints the memory map and halts; no inference |
| x86-64 kernel | builds in CI | No recorded boot. The entry code expects 64-bit mode, but a Multiboot2 loader starts it in 32-bit mode, and the file has no header that QEMU's `-kernel` accepts |
| Kernel for Jetson Nano (Tegra X1) | builds in CI | Its boot ends with a small ONNX demo on the CPU |
| Kernel for Jetson Orin NX, started by UEFI | works | Leaves UEFI, runs the fan at full speed, watches the temperature, shows a boot screen and runs a 1000 Hz timer tick on the board; the longest run was 64 minutes, with someone beside it. Nothing recovers a kernel that hangs, so do not leave it alone |
| IBM Granite on the bare Jetson Orin NX, on the CPU | works, own build only | Kernel feature `llm`: reads the model from the USB stick and answers one prompt on one core, with the answer on serial; [measured](docs/benchmarks/granite-orin-bare-metal.md) with `granite-4.0-350m`. No Linux involved |
| The GPU on the bare Jetson Orin NX | in progress | Not merged (open pull requests #297 to #301): a GPU driver of our own |
| Network stack, USB, SDR, sensors, field buses, file systems | library only | See the [crate table](#workspace-crates) |
| AMD and Intel GPUs | library only | Device models without access to real hardware |

## In numbers

A script takes these numbers from the source and CI compares them
([`scripts/check_docs_counts.py`](scripts/check_docs_counts.py); `--list` prints how each one is counted).

- **<!--count:onnx-operators-->136<!--/count--> ONNX operators**, including the `com.microsoft` operators that language models use. Not every
  operator accepts every data type. The [coverage roadmap](docs/onnx-coverage-roadmap.md) lists what is missing.
- **<!--count:syscalls-->73<!--/count--> syscall numbers.** Some handlers still only return "not supported", among them all
  that load or run a model and all for messages between tasks.
- **At least <!--count:test-floor-->5,000<!--/count--> tests** in the default test group (<!--count:test-crates-->18<!--/count--> crates): CI fails if fewer run. Further
  groups test optional features. A CI job also fails below <!--count:coverage-floor-->93<!--/count-->% line coverage; it does not block a merge.
- **<!--count:workspace-members-->28<!--/count--> workspace members:** <!--count:product-crates-->26<!--/count--> SmallAIOS crates and <!--count:tool-crates-->2<!--/count--> developer tools.
- **<!--count:tla-models-->24<!--/count--> TLA+ models** and **<!--count:spin-models-->7<!--/count--> SPIN models** run in CI; see [Formal Verification](#formal-verification)
  for what they do and do not show.
- **Less than 15 MB** for each bare-metal kernel and for the container image; CI fails above this. The
  x86-64 container image had 555 KB on 2026-12-25.

MC/DC coverage (the kind aviation software needs) is planned and not measured today.

## Security status

SmallAIOS is a prototype. Before you deploy it, know what is **not** protected today:

- **The container serves plain HTTP** on all interfaces, without TLS and without login.
  Put a proxy that ends TLS and checks clients in front of it.
- **QUIC and HTTP/3 are not secure.** Key derivation, packet encryption and the transcript hash in
  `net/src/quic/` are XOR stand-ins. No program uses this code; do not use it to protect data.
- **ML-KEM-768 and ML-DSA-65 have not been checked against official test vectors yet**, and they are
  below the parameter sets of CNSA 2.0 (ML-KEM-1024, ML-DSA-87). A plan to close both gaps,
  `pqc-cnsa2-migration-v1`, is being written.
- **Model signatures are not checked** when the container loads a model.

What works: with the build feature `audit-export`, the container sends its audit log to an immudb server
over TLS 1.3 (see [docs/tls-client.md](docs/tls-client.md)). The control-by-control status is in the
[System Security Plan](docs/security/nist-800-53-ssp.md), the state of each cryptographic primitive in
[docs/crypto-validation.md](docs/crypto-validation.md).

## Architecture

![SmallAIOS Architecture](https://kroki.io/plantuml/svg/eNp9Vd9v4zYMfs9fQXQPa7Emvd16va0ognPsZBe0-bE4KQose1Bt1hEqS4YkNzW2_e8jXTvNJYe9GDT5kfpEUuQX54X1Za4gzoVSwXgWQ2CTjfSY-NJi50e4RSzAb6SDJ6kQHOOuYTEMosmwl6eQCGslOpAepHYyRRCgpH7ukW-gFCRWeDILnQIhzdZdQ2oSdyH2jrlQJpOJUN0XidteQXw67lnqQliRQ2LywmjUPvYVEbDkInSmcA-S4pMolR8Z7aciRziJMTMIq_HJHshtRGq2UmfwJJTD750Af3cABiJ5zqwpdRoaZezNzdbYZ9fvww_Rp9Gn4S8MMTZFe2j--DkYXn34XgQlH62wFYNGw9Fvw8-HMfYBP4eXH0adfzsbzqXzaNH4qsBOp6CwIqPbDbW31UlN9s-Q7iykRrvWp3dSl69QWJOgc2d_wTs34SCcTRk_EBa7OXqh4BmtRuXWOuCSX13CP7AYx2H3_hoejfHnVHXUIFNKurGwEcqv9euvV92rSwKUUhFCG64H3yStfQ7OHEzoHu-8Y7Qvkrg11GfT6QMsSu1ljmv9Eygqa8nA3KTE6yDWbLFkp6BMqdPwtTDWE-HlXQyJklS7tb6jJtKkmwhNUfJad2oK35X6MBnBKuJg43nIhvfsk4l0bJrP4vHDkXEeP7BxVL-EioqTuyPMKGbIFOn0ZTi_GM-J0tflcn7xca3_WI1DONXGg8OEGv_syHs6XH6Ts8jKF7Rtygalo2ireEDfOFqs9RytLDZohTqKFC3u2eX3-ap5g2s9vR9H44B8g0m01mPtUfFPUSg8cie_b4iMuJ-Fl0af1LecRm-UbusuWusJ5sZWXBIqJ3ejSzaYlgrtOaeKXreip98cAUar6rAot8MFB4w5M9JXax3aqvAms6LY0N9pIgrxKJX0NG7-P1I8rGsYtwyAH9BhQ8Xh17cHlBelP75_OJmTmThBt9tvIu7-yJVyQ0-q_uXWZLnX69ed1eq5lVqZO6eVucatzFVqfTnlrZ7y2xlMajWHb0TqrUZiLIktlDA7NcutnijsYrDc6olOG5DFVj2Ka5Ev0Yispd-dTNx3MnHfydxmrdxRmCHNeyuzjae03TxSE10347MPmUWaKzcXrO1DXRHwJhXVO_RtSvahQqXMdofdr3kzg-rFQs3tMT0n_8fS81CiGZjVi8HUm8nRlKKBx0fBVvoNL6sKmVrAK4k2EhZE2FFgOA2FzcxZDyLhqH2ugSYINb1QPYI3D4gu696i0cChKUkbpJnC9EeDP9sQlvXhKgrISIO82Y37M6_XoTPfUtX5Qh9ee_8ByjdiZA==)

The picture is made from [`docs/architecture.puml`](docs/architecture.puml). After a change to that file run
`python3 scripts/check_docs_counts.py --fix`, which writes the new link into this file. More views are in
[`docs/architecture/`](docs/architecture/).

## Workspace Crates

| Crate | Description | State |
|-------|-------------|-------|
| `smallaios-kernel` | Boot support and memory map used by the kernels; scheduler, syscalls and safety checks | works in part: no kernel starts the scheduler |
| `smallaios-compute` | Common interface for GPU back ends | library only |
| `smallaios-sched-types` | Types shared by the scheduler and the ONNX runtime | works |
| `smallaios-security` | SHA-3, AES-256-GCM, post-quantum and classical cryptography, capabilities, audit records, compliance data | works in part: used by the TLS client and audit export |
| `smallaios-onnx-rt` | ONNX runtime: protobuf parser, <!--count:onnx-operators-->136<!--/count--> operators, language model code (tokenizer, sampling, Granite) | works |
| `smallaios-ipc` | Publish/subscribe and dataflow runner in the style of Zenoh | library only: the container can start the runner, but it has no network transport |
| `smallaios-net` | IPv4/IPv6, TCP/UDP, HTTP/2; QUIC and HTTP/3 framing with stand-in cryptography (**not secure**) | library only, except HTTP/2 for audit export |
| `smallaios-posix` | Small POSIX compatibility layer | library only |
| `smallaios-fs` | GPT, squashfs, F2FS, overlay and raw-flash file systems | library only |
| `smallaios-auth` | Password file, roles and login | works in part: used by audit export |
| `smallaios-mgmt` | Typed configuration and audit ring | works in part: used by audit export |
| `smallaios-audit-export` | Client that sends the audit log to an immudb server | works, optional |
| `smallaios-tls-client` | TLS 1.3 client over TCP | works, optional |
| `smallaios-container` | HTTP server, model loading, health checks | works; `/metrics` counts loaded models and inference requests, nothing else |
| `smallaios-bus` | CAN, ARINC 429/664, MIL-STD-1553, SpaceWire, CCSDS, DDS, FPGA | library only: the container can start a CAN bridge, but only with a simulated controller |
| `smallaios-peripheral` | I2C, SPI, GPIO, UART, CSI camera, I2S audio | library only |
| `smallaios-usb` | xHCI host controller, descriptors, gadget framework | library only |
| `smallaios-sdr` | HackRF and PlutoSDR radios, IQ signal processing | library only |
| `smallaios-arch-x86_64` | x86-64 boot, serial port and hardware support | builds in CI, no recorded boot |
| `smallaios-arch-aarch64` | AArch64 boot, exceptions, GICv3 interrupts and timer; Tegra X1 and Tegra234 variants | works in QEMU and on Jetson Orin NX |
| `smallaios-arch-riscv64` | RISC-V boot, serial port, SBI and hardware support | works in QEMU: boots and halts |
| `smallaios-arch-nvidia` | NVIDIA GPU device model and Tegra X1 driver code. The CUDA path of the container is in `onnx-rt` | library only, except Tegra X1 status output |
| `smallaios-arch-amd` | AMD GPU device model | library only |
| `smallaios-arch-intel-gpu` | Intel GPU device model | library only |
| `smallaios-arch-apple` | Apple GPU back end (Metal) for macOS | library only |
| `smallaios-bench` | Benchmarks | developer use |
| `smallaios-coverage-probe` | Compares the operators of an ONNX model with the runtime | developer tool |
| `xtask` | Creates the code for a new configuration field | developer tool |

## Quick Start

Requires Rust nightly (`nightly-2026-02-01`). The toolchain is pinned in `rust-toolchain.toml`.

```bash
# Run tests
cargo test -p smallaios-kernel -p smallaios-security -p smallaios-net

# Build bare-metal kernel (x86-64)
RUSTFLAGS="-C link-arg=-Tarch/x86_64/linker.ld -C code-model=kernel" \
  cargo build --release --target x86_64-unknown-none -p smallaios-arch-x86_64 \
  -Z build-std=core,compiler_builtins,alloc

# Build bare-metal kernel (AArch64)
RUSTFLAGS="-C link-arg=-Tarch/aarch64/linker.ld" \
  cargo build --release --target aarch64-unknown-none -p smallaios-arch-aarch64 \
  -Z build-std=core,compiler_builtins,alloc

# Build bare-metal kernel (RISC-V)
RUSTFLAGS="-C link-arg=-Tarch/riscv64/linker.ld" \
  cargo build --release --target riscv64gc-unknown-none-elf -p smallaios-arch-riscv64 \
  -Z build-std=core,compiler_builtins,alloc

# Boot in QEMU (RISC-V)
qemu-system-riscv64 -machine virt -cpu rv64 -m 512M -nographic \
  -bios default -kernel target/riscv64gc-unknown-none-elf/release/smallaios-riscv64
```

### Container deployments

| Surface | Dockerfile | Compose profile | Image size | Hardware |
|---------|-----------|-----------------|-----------|----------|
| CPU only (slim, scratch base) | `Dockerfile` | (default) | < 1 MB | x86-64 / ARM64 hosts |
| x86 + discrete NVIDIA GPU | `Dockerfile.cuda` | `gpu` | ~3 GB | x86-64 + Hopper / Blackwell / Ada / Ampere data-center GPUs |
| Jetson Orin — slim | `Dockerfile.jetson.slim` | `jetson-slim` | ~4 GB | Jetson Orin Nano Super / NX / AGX (JetPack 6 / L4T R36.4+) — recommended for production |
| Jetson Orin — full JetPack | `Dockerfile.jetson` | `jetson` | ~10 GB | Same hardware; bundles full JetPack 6 (TensorRT, VPI, NPP, multimedia) — convenience target for first-time bring-up |

See [docs/jetson-quickstart.md](docs/jetson-quickstart.md) for the Jetson workflow and the slim/full trade-offs.

```bash
docker compose up                                  # CPU
docker compose --profile gpu up --build            # x86 + discrete GPU
docker compose --profile jetson-slim up --build    # Jetson Orin (recommended)
docker compose --profile jetson up --build         # Jetson Orin (full JetPack base)
```

### Unikernel deployments

| Surface | Build / run | Hardware | Status |
|---------|-------------|----------|--------|
| QEMU ARM64 | `just run-arm` | Any host with QEMU | Works: runs a timer tick; no inference |
| QEMU RISC-V | `just run-riscv`, or the command under [Quick Start](#quick-start) | Any host with QEMU | Works: boots and halts; no inference |
| QEMU x86-64 | `just run-x86` | Any host with QEMU | Builds; no recorded boot (see [What runs today](#what-runs-today)) |
| Jetson Orin under KVM (smoke test) | `just run-jetson-kvm SSH_HOST=user@orin` | Jetson Orin (any carrier) on JetPack 6 / L4T R36.4+ | Phase 1 of [`unikernel-orin-bringup-v1`](openspec/changes/unikernel-orin-bringup-v1/) |
| Jetson Orin bare metal (UEFI USB) | `just build-jetson-usb-image` then `dd` | Jetson Orin via USB stick | Phase 2 of [`unikernel-orin-bringup-v1`](openspec/changes/unikernel-orin-bringup-v1/) — leaves UEFI, drops from EL2 to EL1 and runs a 1000 Hz tick on real hardware; a run of ten minutes or more is still to do |

See:
- [docs/jetson-kvm-quickstart.md](docs/jetson-kvm-quickstart.md) — Jetson KVM unikernel workflow (Phase 1)
- [docs/jetson-orin-uefi-boot.md](docs/jetson-orin-uefi-boot.md) — Jetson Orin UEFI USB-boot quickstart (Phase 2)

## CI/CD

The [CI pipeline](.github/workflows/ci.yml) runs on every pull request and on every push to `develop` and `main`:

- Format check (`cargo fmt`) and Clippy lint
- Unit tests: the default group (at least <!--count:test-floor-->5,000<!--/count--> tests in <!--count:test-crates-->18<!--/count--> crates) and groups for optional features
- Bare-metal builds (x86-64, AArch64, RISC-V) and their size (< 15 MB)
- QEMU boot tests for AArch64 and RISC-V. Each reads the boot log. The RISC-V test was repaired on 2026-12-31 and has passed on a PC, not yet in a CI run
- TLA+ and SPIN models
- Code coverage (Codecov) and static analysis (SonarCloud)

The [documentation workflow](.github/workflows/docs.yml) checks the numbers in this file, the syntax of every diagram
and the build of the documentation site. It does not block a merge.

See [docs/code-quality.md](docs/code-quality.md) for how to handle a CodeQL alert.

## Formal Verification

<!--count:tla-models-->24<!--/count--> TLA+ models of protocols and algorithms are checked in CI. A model checker tries every state of a
**small model**; it does not check the Rust code. In the run of 2026-12-31 on `develop` (`e938b9b`) all of them passed. A model
that fails or reaches its time limit fails the job. No model is checked for deadlocks: TLC runs with that check switched off.

- **Kernel**: BuddyAllocator, Scheduler, SecurityGate, PolicyUpdate
- **Bus protocols**: CanArbitration, Arinc429Scheduler, AfdxVirtualLink, Mil1553Protocol, SpaceWireLink, DdsReliableDelivery, DdsDiscovery
- **Networking**: QuicFlowControl, QuicMigration
- **Peripherals**: I2CArbitration, SPIProtocol, GPIOInterrupt, UARTFlowControl, CSIFrameBuffer, I2SRingBuffer, USBEnumeration, XhciTransferRing, IQRingBuffer
- **Audit export**: AuditExport
- **Jetson Orin**: BpmpChannel

<!--count:spin-models-->7<!--/count--> SPIN models also run in CI, but **most of them do not pass today**. Two are verified (`TcpStateMachine`,
`ipc_pubsub`). In three the checker finds an error (`InferencePipeline`, `quic_handshake`, `scheduler_fairness`),
`PubSubRouting` runs out of memory and `lockout` does not run. [formal/known-failures.toml](formal/known-failures.toml)
names these five with the reason. The job fails when the result of any model differs from that list (Spin 6.5.4 on a PC,
2026-12-31).

The Lean 4 proofs in `formal/lean4/` are experimental; CI does not check them.

## License

Apache License 2.0 — see [LICENSE](LICENSE).
