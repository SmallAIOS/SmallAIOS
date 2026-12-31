# SmallAIOS

**A minimal, secure, Rust-based operating system kernel purpose-built for AI inference workloads.**

[![CI](https://github.com/SmallAIOS/SmallAIOS/actions/workflows/ci.yml/badge.svg)](https://github.com/SmallAIOS/SmallAIOS/actions/workflows/ci.yml)
[![codecov](https://codecov.io/gh/SmallAIOS/SmallAIOS/branch/main/graph/badge.svg)](https://codecov.io/gh/SmallAIOS/SmallAIOS)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

SmallAIOS is a prototype of an operating system for one job: answering requests with an AI model.
It is written from scratch in `#![no_std]` Rust, without C libraries for inference or cryptography
(the optional NVIDIA path uses NVIDIA's CUDA libraries).
Today the part that does this job is a container on Linux. The bare-metal kernels boot, but do not serve a model yet.

## What runs today

Words used in this file: **works** — a program that you can run today uses it. **Library only** — the
code and its tests exist, but no such program uses it. **Planned** — not on the `develop` branch.

| Part | State | What it does today |
|------|-------|--------------------|
| Container (x86-64 and ARM64 Linux) | works | Loads ONNX models and answers over HTTP: `/v1/inference`, `/v1/chat/completions`, `/v1/messages` |
| IBM Granite language model on the CPU | works | Container feature `safetensors`; [measured](docs/benchmarks/granite-cpu-m0.md) with `granite-4.0-350m` |
| NVIDIA GPU | works | Container feature `cuda`, through NVIDIA's CUDA libraries; validated on Jetson Orin NX |
| Audit log export | works | Container feature `audit-export`, to an immudb server over TLS 1.3 |
| AArch64 kernel in QEMU | works | Boots, sets up memory and interrupts, then runs a 1000 Hz timer tick; no inference |
| x86-64 and RISC-V kernels in QEMU | works | Boot, print the memory map and halt; no inference |
| Kernel for Jetson Nano (Tegra X1) | builds in CI | Its boot ends with a small ONNX demo on the CPU |
| Kernel for Jetson Orin NX, started by UEFI | in progress | Reaches the kernel on the hardware. Timer tick, Granite on the CPU and a GPU driver of our own are in progress, not merged (pull requests #289 to #301) |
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
- **<!--count:tla-models-->23<!--/count--> TLA+ models** and **<!--count:spin-models-->7<!--/count--> SPIN models** run in CI; see [Formal Verification](#formal-verification)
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

![SmallAIOS Architecture](https://kroki.io/plantuml/svg/eNqdVV1v2jAUffevsNhL94DKugJBqlBDSNZoJTA8qmorD1ZyCxGOjRynHVr73-uklHwxrc0LinzOPfee-yEuY0WlSiKGSUQZM90pwab016ECXyUSULwJ-ZZKGmFfRFvBgSuidgyw1ATKV6xICeCeJkw5giuPRoBbBFYC8MJtFUjxmgbiMeQrfE9ZDOhYCvwXYTyi_mYlRcIDSzAhLy40IHfDIf407tmmY6QUIQOQVfhsYHRGg2MKMciH0IdMo-t07a9VjQLhrG_avc4xlQ1IDizlOLYzsPtVkQL-xTrvOMc0qG5yyrC7tmHXrLyhfcewjDF6RmirBehKt9ROXeJrugPZwrnptGG_Ld14GnKQ-FRnlNCegKIMZyHLnFzSI6-O41wy70EmOvW8WzxPuAojWBbhFHRnFj75BVysP9ew2ZS4t9jSM6WqBnqg8MlPa3b6Y-Fa9VgCfiJDtasBCzLS5sh4nlpM4jJe9PU9G0Lu6jCUzNQreseJv4YgYbpjT3gCkdCtfcJkF_v6GGL9eWVeLwvBpQzFO9HVXFEZPOqm5yn3U8wS_jF67d758vCavpmpQvVx7hKrfVN--zZb3HHvxh27pq7JnIz1r8sVsAJNV_af-bf12fH2sDLRd0cVR_3uoNIO6ArLy3SgfWQcqLx0DTXKy9lQpLrEDWXyZW8oUDuKZjroY2dxSLLf7abhb2fQNH5_MU3D_31cCF0CD_SfI3oBCeNYkw==)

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
| `smallaios-container` | HTTP server, model loading, health checks | works; `/metrics` returns fixed values |
| `smallaios-bus` | CAN, ARINC 429/664, MIL-STD-1553, SpaceWire, CCSDS, DDS, FPGA | library only: the container can start a CAN bridge, but only with a simulated controller |
| `smallaios-peripheral` | I2C, SPI, GPIO, UART, CSI camera, I2S audio | library only |
| `smallaios-usb` | xHCI host controller, descriptors, gadget framework | library only |
| `smallaios-sdr` | HackRF and PlutoSDR radios, IQ signal processing | library only |
| `smallaios-arch-x86_64` | x86-64 boot, serial port and hardware support | works in QEMU: boots and halts |
| `smallaios-arch-aarch64` | AArch64 boot, exceptions, GICv3 interrupts and timer; Tegra X1 and Tegra234 variants | works in QEMU |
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
| QEMU x86-64 / ARM64 / RISC-V | `just run-x86` / `run-arm` / `run-riscv` | Any host with QEMU | Works: AArch64 runs a timer tick, the others boot and halt; no inference |
| Jetson Orin under KVM (smoke test) | `just run-jetson-kvm SSH_HOST=user@orin` | Jetson Orin (any carrier) on JetPack 6 / L4T R36.4+ | Phase 1 of [`unikernel-orin-bringup-v1`](openspec/changes/unikernel-orin-bringup-v1/) |
| Jetson Orin bare metal (UEFI USB) | `just build-jetson-usb-image` then `dd` | Jetson Orin via USB stick | Phase 2 of [`unikernel-orin-bringup-v1`](openspec/changes/unikernel-orin-bringup-v1/) — kernel runs end-to-end on real hardware (interim mode; post-`ExitBootServices` UART deferred to a follow-up) |

See:
- [docs/jetson-kvm-quickstart.md](docs/jetson-kvm-quickstart.md) — Jetson KVM unikernel workflow (Phase 1)
- [docs/jetson-orin-uefi-boot.md](docs/jetson-orin-uefi-boot.md) — Jetson Orin UEFI USB-boot quickstart (Phase 2)

## CI/CD

The [CI pipeline](.github/workflows/ci.yml) runs on every pull request and on every push to `develop` and `main`:

- Format check (`cargo fmt`) and Clippy lint
- Unit tests: the default group (at least <!--count:test-floor-->5,000<!--/count--> tests in <!--count:test-crates-->18<!--/count--> crates) and groups for optional features
- Bare-metal builds (x86-64, AArch64, RISC-V) and their size (< 15 MB)
- QEMU boot tests for RISC-V and AArch64
- TLA+ and SPIN models
- Code coverage (Codecov) and static analysis (SonarCloud)

The [documentation workflow](.github/workflows/docs.yml) checks the numbers in this file, the syntax of every diagram
and the build of the documentation site. It does not block a merge.

## Formal Verification

<!--count:tla-models-->23<!--/count--> TLA+ models of protocols and algorithms are checked in CI. A model checker tries every state of a
**small model**; it does not check the Rust code. In the run of 2026-12-25 on `develop` all of them passed. The job
reports success even if a model fails, so read its log.

- **Kernel**: BuddyAllocator, Scheduler, SecurityGate, PolicyUpdate
- **Bus protocols**: CanArbitration, Arinc429Scheduler, AfdxVirtualLink, Mil1553Protocol, SpaceWireLink, DdsReliableDelivery, DdsDiscovery
- **Networking**: QuicFlowControl, QuicMigration
- **Peripherals**: I2CArbitration, SPIProtocol, GPIOInterrupt, UARTFlowControl, CSIFrameBuffer, I2SRingBuffer, USBEnumeration, XhciTransferRing, IQRingBuffer
- **Audit export**: AuditExport

<!--count:spin-models-->7<!--/count--> SPIN models also run in CI, but **most of them do not pass today**. In the log of the same run, two
finished without an error (`TcpStateMachine`, `ipc_pubsub`). In three the checker found an error and the job still printed
"OK" (`InferencePipeline`, `quic_handshake`, `scheduler_fairness`). `PubSubRouting` ran out of memory and `lockout` gave no result.

The Lean 4 proofs in `formal/lean4/` are experimental; CI does not check them.

## License

Apache License 2.0 — see [LICENSE](LICENSE).
