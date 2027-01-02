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
Today the part that does this job is a container on Linux. The bare-metal kernels for AArch64 and RISC-V in QEMU boot and run no model. The kernel for the Jetson Orin NX answers one prompt per boot with a language model, only with someone beside it; it is not a server.

## What runs today

Words used in this file: **works** — a program that you can run today uses it. **Library only** — the
code and its tests exist, but no such program uses it. **Planned** — not on the `develop` branch.

| Part | State | What it does today |
|------|-------|--------------------|
| Container (x86-64 and ARM64 Linux) | works | Loads ONNX models and answers over HTTP: `/v1/inference`, `/v1/chat/completions`, `/v1/messages` |
| IBM Granite language model on the CPU | works, own build only | Container feature `safetensors`, which no published image contains; [measured](docs/benchmarks/granite-cpu-m0.md) with `granite-4.0-350m` |
| NVIDIA GPU | works, own build only | Container feature `cuda`, which no published image contains; through NVIDIA's CUDA libraries; validated on Jetson Orin NX |
| Audit log export | works, own build only | Container feature `audit-export`, which no published image contains; to an immudb server over TLS 1.3 |
| AArch64 kernel in QEMU | works | Boots, sets up memory and interrupts, then runs a 1000 Hz timer tick; no inference |
| RISC-V kernel in QEMU | works | Boots, prints the memory map and halts; no inference |
| x86-64 kernel | builds in CI | No recorded boot. The entry code expects 64-bit mode, but a Multiboot2 loader starts it in 32-bit mode, and the file has no header that QEMU's `-kernel` accepts |
| Kernel for Jetson Nano (Tegra X1) | builds in CI | Its boot ends with a small ONNX demo on the CPU |
| Kernel for Jetson Orin NX, started by UEFI | works | Leaves UEFI, runs the fan at full speed, watches the temperature, shows a boot screen and runs a 1000 Hz timer tick on the board; the longest run was 64 minutes, with someone beside it. Nothing recovers a kernel that hangs, so do not leave it alone |
| IBM Granite on the bare Jetson Orin NX, on the CPU | works, attended only | Kernel feature `llm`, which the Orin archive of v0.3.0 has: reads the model from the USB stick and answers one prompt on one core, with the answer on serial; [measured](docs/benchmarks/granite-orin-bare-metal.md) with `granite-4.0-350m`. No Linux involved |
| The GPU on the bare Jetson Orin NX | works, attended only | Kernel features `orin-gpu` and `llm`, which the Orin archive of v0.3.0 has: a GPU driver of our own does Granite's matrix products; [measured](docs/benchmarks/granite-orin-ga10b.md) in two attended boots. The answer was faster than on the CPU, the prompt slower. Needs NVIDIA's GPU firmware and our compiled GPU kernels on the USB stick; neither is in this repository |
| Network stack, USB, SDR, sensors, field buses, file systems | library only | See the [crate table](#workspace-crates) |
| AMD and Intel GPUs | library only | Device models without access to real hardware |

## In numbers

A script takes these numbers from the source and CI compares them
([`scripts/check_docs_counts.py`](scripts/check_docs_counts.py); `--list` prints how each one is counted).

- **<!--count:onnx-operators-->136<!--/count--> ONNX operators**, including the `com.microsoft` operators that language models use. Not every
  operator accepts every data type. The [coverage roadmap](docs/onnx-coverage-roadmap.md) lists what is missing.
- **<!--count:syscalls-->73<!--/count--> syscall numbers.** Some handlers still only return "not supported", among them all
  that load or run a model and all for messages between tasks.
- **At least <!--count:test-floor-->7,590<!--/count--> tests** in the default test group (<!--count:test-crates-->18<!--/count--> crates): CI fails if fewer run. Further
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
- **QUIC and HTTP/3 have no cryptography.** The code in `net/src/quic/` handles the framing only and
  refuses every connection. The same holds for DDS security and for TLS in `ipc`: they return an error.
- **The post-quantum algorithms are below CNSA 2.0 and not FIPS validated.** ML-KEM-768 and ML-DSA-65 pass
  the official vectors of NIST (ACVP) and Wycheproof since 2026-12-30; keys and signatures made before that are
  invalid. CNSA 2.0 asks for ML-KEM-1024 and ML-DSA-87, which `pqc-cnsa2-migration-v1` plans. ML-KEM-768 is used
  only by the outbound TLS client, and only when you switch it on. No program uses ML-DSA-65.
- **No model is verified.** The container cannot check a model signature. It refuses a model that carries
  one, loads a model without one, and reports it as "not verified" in the log and under `/v1/models`.
- **Smaller limits:** AES-256-GCM looks up a table with secret bytes, so its timing can leak a key on a shared
  machine; RSA-PSS accepts 2048-bit keys; the bare-metal kernels have no random numbers; the tables in
  `security/src/compliance` are not evidence; the files of a release are not signed. The
  [notes of v0.3.0](docs/releases/v0.3.0.md#not-protected-today) have the full list.

Code that is not finished returns an error instead of a false "yes" (change `security-honest-refusal-v1`).

What works: with the build feature `audit-export`, the container sends its audit log to an immudb server
over TLS 1.3 (see [docs/tls-client.md](docs/tls-client.md)). The control-by-control status is in the
[System Security Plan](docs/security/nist-800-53-ssp.md), the state of each cryptographic primitive in
[docs/crypto-validation.md](docs/crypto-validation.md), and every use of cryptography in
[docs/crypto-inventory.md](docs/crypto-inventory.md).

## Architecture

![SmallAIOS Architecture](https://kroki.io/plantuml/svg/eNp9Vd9v4kYQfuevGKUPTdRArtdcro0idMZADyUQiiGKVPdhY0_sVda71u46xGr7v3fGYMLBqS_WePab2W_n5xfnhfVVoSAqhFLB5D6CwCa59Jj4ymLnR7hFLMHn0sGzVAiOcdewGAXD6ahXpJAIayU6kB6kdjJFEKCkfumRbaAUJFZ4OhY6BUKatbuG1CTuQuxdc6FMJhOhuq8S172S-HTci9SlsKKAxBSl0ah95GsiYMlE6EzhHiTFZ1EpPzbaz0SBcBJhZhBWk5M9kMtFatZSZ_AslMPv3QB_dwAGInnJrKl0Ghpl7M3N2tgX1-_DD8NP40-jXxhibIr28Pjj52B09eF7HpR8ssLWDBqPxr-NPh_62Af8HF5-GHf-7eQcS-fRovF1iZ1OSW5FRq8baW_rk4bsnyG9WUiNNtand1JXb1Bak6BzZ3_BOzfhILyfMX4gLHYL9ELBC1qNysU64JRfXcI_sJhEYffhGp6M8eeUddQgUwq6sZAL5WP99utV9-qSAJVUhNCG88EvSRubgzsHU3rHO-8I7askblvq97PZIywq7WWBsf4JFKW1YmBhUuJ14Ot-sWSjoEqp0vCtNNYT4eVdBImSlLtY31ERadJNhSYvRaM7NaXvSn0YjGA1ZGeTecgH79GnI9Lx0fw-mjweHc6jRz4cN51QU3IKd4QZRwyZId2-DOcXkzlR-rpczi8-xvqP1SSEU4vPlaOe8IZKT2sq6LMjL7PR8pvYDa18RduGblA58rqKBvSNhotYz9HKMkcr1JGn4eKBTX6fr7a9GOvZw2Q4Ccg2mA5jPdEeFf-UpcIjc7L7hsiY61p4afRJ89rZcEPptqmmWE-xMLbm1FBauSpdkmNaKbTnHDLqckUjYHsFGK3qw-TcjhbsMMKkstLXsQ5tXXqTWVHm9HeaiFI8SSU9jZ3_9xSNmlxGLQPgRjosrCj8ummkoqz88fvD6ZyOiRN0u_2tx90fmVJsqLWaXy5Rlnu9flNhrZ5LqpW5glqZc9zKnKXWlkPe6im-ncG0UbP7rUg1tpUYS2ILJcxOzXKrJwo7Hyy3eqLTOmSxVY-jRuRHbEXW0u9OJu47mbjvZC6zVu4ozJDmvpVZ7ilsN09URNfbMdqHzCLNl5sL1vahyQi1RCrqd-hmWvahRqXMeofdz_l2FjULhorbY3pO9k-V5-FEszBrFoRpNpSjaUWDj6-CtfQ5L60amVrAq4k2E5ZE2JFjOA2FzcxZD4bCUflcA00SKnqhegTfNhA91m280eChacntvJnG9EcLIMsJy_pwNQzokAb6dkfuz75eh-7chKrzhT68_v4DuYFldg==)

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
| `smallaios-net` | IPv4/IPv6, TCP/UDP, HTTP/2; QUIC and HTTP/3 framing without cryptography (refuses to connect) | library only, except HTTP/2 for audit export |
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
| `smallaios-arch-nvidia` | NVIDIA GPU device model, Tegra X1 driver code, and the GPU driver for the bare Jetson Orin NX (`src/tegra234`). The CUDA path of the container is in `onnx-rt` | the Orin NX driver works, attended only; the rest is library only, except Tegra X1 status output |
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
| Jetson Orin bare metal (UEFI USB) | `just build-jetson-usb-image` then `dd` | Jetson Orin via USB stick | Phase 2 of [`unikernel-orin-bringup-v1`](openspec/changes/unikernel-orin-bringup-v1/) — leaves UEFI, drops from EL2 to EL1 and runs a 1000 Hz tick on real hardware; the longest run was 64 minutes, with someone beside it |

See:
- [docs/jetson-kvm-quickstart.md](docs/jetson-kvm-quickstart.md) — Jetson KVM unikernel workflow (Phase 1)
- [docs/jetson-orin-uefi-boot.md](docs/jetson-orin-uefi-boot.md) — Jetson Orin UEFI USB-boot quickstart (Phase 2)

## CI/CD

The [CI pipeline](.github/workflows/ci.yml) runs on every pull request and on every push to `develop` and `main`:

- Format check (`cargo fmt`) and Clippy lint
- Unit tests: the default group (at least <!--count:test-floor-->7,590<!--/count--> tests in <!--count:test-crates-->18<!--/count--> crates) and groups for optional features
- Bare-metal builds (x86-64, AArch64, RISC-V) and their size (< 15 MB)
- QEMU boot tests for AArch64 and RISC-V. Each reads the boot log. The RISC-V test was repaired on 2026-12-31 and has passed in CI since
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
names these five with the reason. The job fails when the result of any model differs from that list; on 2026-12-31 it passed on `develop`.

The Lean 4 proofs in `formal/lean4/` are experimental; CI does not check them.

## License

Apache License 2.0 — see [LICENSE](LICENSE).

Product names such as IBM Granite and NVIDIA Jetson belong to their owners. This project uses them
only to say what it works with. It is not affiliated with these companies or endorsed by them.
