# SmallAIOS

**A minimal, secure, Rust-based operating system kernel purpose-built for AI inference workloads.**

[![CI](https://github.com/SmallAIOS/SmallAIOS/actions/workflows/ci.yml/badge.svg)](https://github.com/SmallAIOS/SmallAIOS/actions/workflows/ci.yml)
[![codecov](https://codecov.io/gh/SmallAIOS/SmallAIOS/branch/main/graph/badge.svg)](https://codecov.io/gh/SmallAIOS/SmallAIOS)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

SmallAIOS is a clean-room `#![no_std]` Rust unikernel that boots directly to ONNX inference
with ~46 syscalls (vs Linux ~450). It targets bare-metal, VM, and containerized deployment
on x86-64, ARM64, and RISC-V platforms.

## Features

- **Single purpose** — Boot to ONNX inference. Nothing else.
- **6 architectures** — x86-64, AArch64, RISC-V 64, NVIDIA GPU, AMD GPU, Intel GPU
- **Post-quantum crypto** (library, used by the TLS client when asked for) — ML-KEM-768 and ML-DSA-65, alone or as hybrids with X25519 and Ed25519; not yet checked against official test vectors
- **Network library** — IPv4/IPv6, TCP/UDP; QUIC and HTTP/3 framing with stand-in cryptography (**not secure**, see below)
- **TLS 1.3 client** — clean-room, over TCP, used by the optional audit export; there is no TLS server
- **ONNX operators** — 29 in `develop`, 109 after Phase 1 PRs land; see the [coverage roadmap](docs/onnx-coverage-roadmap.md) for the full plan
- **Formally verified** — 19 TLA+ models, SPIN protocols, Lean 4 proofs
- **4,143 tests** — Zero clippy warnings, MC/DC coverage on safety-critical paths
- **< 15 MB** — Release binary per architecture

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

<details>
<summary>Diagram source (PlantUML)</summary>

See [`docs/architecture.puml`](docs/architecture.puml)
</details>

## Workspace Crates

| Crate | Description |
|-------|-------------|
| `smallaios-kernel` | Core kernel: scheduler, memory, syscalls, HAL |
| `smallaios-arch-x86_64` | x86-64 HAL: boot, GDT, IDT, APIC, paging |
| `smallaios-arch-aarch64` | AArch64 HAL: boot, GICv3, paging, SVE |
| `smallaios-arch-riscv64` | RISC-V HAL: boot, PLIC, CLINT, SBI |
| `smallaios-arch-nvidia` | NVIDIA GPU HAL: PCIe, compute, PTX |
| `smallaios-arch-amd` | AMD GPU HAL: RDNA/CDNA, wavefront, HIP |
| `smallaios-arch-intel-gpu` | Intel GPU HAL: Xe, EU compute, SPIR-V |
| `smallaios-onnx-rt` | ONNX runtime: protobuf parser, 29 operators in `develop` (109 after Phase 1) — see [coverage roadmap](docs/onnx-coverage-roadmap.md) |
| `smallaios-security` | Capabilities, PQC crypto, audit, compliance |
| `smallaios-net` | IPv4/IPv6, TCP/UDP; QUIC/HTTP3 framing with stand-in cryptography (not secure) |
| `smallaios-ipc` | Zenoh-inspired pub/sub with security gate |
| `smallaios-posix` | Minimal POSIX compatibility layer |
| `smallaios-container` | Container interface, health, metrics |
| `smallaios-bus` | CAN, ARINC 429/664, MIL-STD-1553, SpaceWire, DDS, FPGA |
| `smallaios-peripheral` | I2C, SPI, GPIO, UART, CSI camera, I2S audio |
| `smallaios-usb` | xHCI host, descriptors, gadget framework |
| `smallaios-sdr` | HackRF, PlutoSDR, IQ processing pipeline |
| `smallaios-bench` | Benchmarks and performance testing |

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
| CPU only (slim, scratch base) | `Dockerfile` | (default) | ~1 MB | x86-64 / ARM64 / RISC-V hosts |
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
| QEMU x86-64 / ARM64 / RISC-V | `just run-x86` / `run-arm` / `run-riscv` | Any host with QEMU | Working |
| Jetson Orin under KVM (smoke test) | `just run-jetson-kvm SSH_HOST=user@orin` | Jetson Orin (any carrier) on JetPack 6 / L4T R36.4+ | Phase 1 of [`unikernel-orin-bringup-v1`](openspec/changes/unikernel-orin-bringup-v1/) |
| Jetson Orin bare metal (UEFI USB) | `just build-jetson-usb-image` then `dd` | Jetson Orin via USB stick | Phase 2 of [`unikernel-orin-bringup-v1`](openspec/changes/unikernel-orin-bringup-v1/) — kernel runs end-to-end on real hardware (interim mode; post-`ExitBootServices` UART deferred to a follow-up) |

See:
- [docs/jetson-kvm-quickstart.md](docs/jetson-kvm-quickstart.md) — Jetson KVM unikernel workflow (Phase 1)
- [docs/jetson-orin-uefi-boot.md](docs/jetson-orin-uefi-boot.md) — Jetson Orin UEFI USB-boot quickstart (Phase 2)

## CI/CD

The [CI pipeline](.github/workflows/ci.yml) runs on every push and PR:

- Format check (`cargo fmt`)
- Clippy lint (all host-testable crates)
- Unit tests (4,143 tests across 12 crates)
- Bare-metal builds (x86-64, AArch64, RISC-V)
- RISC-V QEMU smoke test
- Binary size validation (< 15 MB)
- TLA+ formal verification (19 models)
- Code coverage (Codecov)
- Static analysis (SonarCloud)

## Formal Verification

19 TLA+ models verify correctness of critical subsystems:

- **Kernel**: BuddyAllocator, Scheduler, SecurityGate, PolicyUpdate
- **Bus protocols**: CanArbitration, Arinc429Scheduler, AfdxVirtualLink, Mil1553Protocol, SpaceWireLink, DdsReliableDelivery, DdsDiscovery
- **Networking**: QuicFlowControl, QuicMigration
- **Peripherals**: I2CArbitration, SPIProtocol, GPIOInterrupt, UARTFlowControl, CSIFrameBuffer, I2SRingBuffer

## License

Apache License 2.0 — see [LICENSE](LICENSE).
