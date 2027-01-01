# SmallAIOS Architecture

SmallAIOS is a Rust workspace with <!--count:workspace-members-->28<!--/count--> members: <!--count:product-crates-->26<!--/count--> crates and <!--count:tool-crates-->2<!--/count--> developer tools (`xtask`, `tools/coverage-probe`). The crates form four layers. A crate may depend on crates of its own layer or of a lower one. There is one accepted exception, from the ONNX runtime to the GPU crates.

This document describes the `develop` branch: the layers, the dependencies, the reasons for the design and the proof that there are no cycles.

## What Runs Today

The same crates are used in two separate ways. The bare-metal kernels do **not** start the container crate.

| Part | State | Where to look |
|------|-------|---------------|
| Container: ONNX inference and chat over plain HTTP, on the CPU | works | `container/src/main.rs` |
| Container with CUDA on Jetson Orin | works | `onnx-rt/src/cuda/`, `docs/jetson-quickstart.md` |
| Audit export over TLS 1.3 (feature `audit-export`, off by default and in no published image) | works | `container/src/audit_export_runtime/` |
| AArch64 kernel under QEMU: heap, GICv3, 1000 Hz tick, then idle | works | `arch/aarch64/src/lib.rs` |
| RISC-V kernel under QEMU: prints the memory map and halts | works | `arch/riscv64/src/lib.rs` |
| Jetson Orin NX through UEFI: leaves UEFI, runs at EL1 with a 1000 Hz tick; runs the fan and watches the temperature, shows a boot screen; longest run 64 minutes with someone beside it, still uses UEFI's page tables | works | `arch/aarch64/src/boot_uefi.rs`, [`jetson-orin-uefi-boot.md`](jetson-orin-uefi-boot.md) |
| x86-64 kernel: written to print the memory map and halt. The entry code expects 64-bit mode, but a Multiboot2 loader starts it in 32-bit mode, and the file has no header that QEMU's `-kernel` accepts | built, no recorded boot | `arch/x86_64/src/boot.rs` |
| Jetson Nano kernel: small demo of three operators on the CPU | built, no boot test in CI | `arch/aarch64/src/onnx_demo.rs` |
| TCP/IP and QUIC, IPC transport, POSIX calls, file systems, bus, USB, SDR and peripheral drivers | library only | the crates below |
| Task scheduler, capabilities, verified boot, network, IPC and storage in a bare-metal kernel | planned | no `kernel_main` calls them |
| Granite on the bare Jetson Orin NX, on the CPU (feature `llm`): one prompt, one core, answer on serial | works, attended only; in the Orin archive of v0.3.0 | `arch/aarch64/src/boot_uefi.rs`, [`benchmarks/granite-orin-bare-metal.md`](benchmarks/granite-orin-bare-metal.md) |
| The GPU on the bare Jetson Orin NX (feature `orin-gpu`): Granite's matrix products, through a driver of our own | works, attended only; in the Orin archive of v0.3.0 | `arch/nvidia/src/tegra234/`, [`benchmarks/granite-orin-ga10b.md`](benchmarks/granite-orin-ga10b.md) |

"Library only" means: the code is built and tested, but no program does its real work with it yet. The diagrams in [`docs/architecture/`](architecture/README.md) show the same states in color.

## 4-Layer Model

```
┌─────────────────────────────────────────────────────────────────────┐
│  LAYER 3 — Integration                                              │
│    container         HTTP server, model loading, chat endpoints     │
│    bench             benchmarks (development only)                  │
├─────────────────────────────────────────────────────────────────────┤
│  LAYER 2 — HAL / Drivers                                            │
│    CPU               arch/x86_64   arch/aarch64   arch/riscv64      │
│    GPU               arch/nvidia   arch/apple                       │
│                      arch/amd, arch/intel_gpu (device models)       │
│    Devices           peripheral   bus   sdr                         │
├─────────────────────────────────────────────────────────────────────┤
│  LAYER 1 — Core Services                                            │
│    Inference         onnx-rt                                        │
│    Communication     net   ipc   tls-client   usb                   │
│    Management        auth   mgmt   audit-export                     │
│    Files             posix   fs                                     │
├─────────────────────────────────────────────────────────────────────┤
│  LAYER 0 — Foundation                                               │
│    kernel            memory, timer, scheduler, syscall table        │
│    security          capabilities, cryptography, formal gate        │
│    compute           back-end interface, tensor buffers             │
│    sched-types       operator classes and time budgets              │
│                                                                     │
│    kernel ──▶ security      kernel ──▶ sched-types                  │
└─────────────────────────────────────────────────────────────────────┘

  Dependency direction: Layer 3 → Layer 2 → Layer 1 → Layer 0
  Exception (optional): onnx-rt (1) ┄┄▶ arch/nvidia, arch/apple (2)
```

### Crate-to-Layer Assignment

| Layer | Crate | Role | State |
|-------|-------|------|-------|
| 0 | `smallaios-kernel` | Memory management, timer, cooperative scheduler, syscall table | works: memory map, heap and timer; the rest is library only |
| 0 | `smallaios-security` | Cryptography, capability system, formal gate | works: cryptography for audit export; the rest is library only |
| 0 | `smallaios-compute` | Interface for compute back ends: device registry, kernel dispatch, tensor buffers | library only |
| 0 | `smallaios-sched-types` | Shared types: `OperatorClass`, `OperatorBudget`, `BudgetResult` | works |
| 1 | `smallaios-onnx-rt` | ONNX runtime written from scratch: protobuf parser, optimizer, <!--count:onnx-operators-->136<!--/count--> operators, CUDA code, language models | works |
| 1 | `smallaios-net` | IPv4/IPv6, TCP/UDP, ARP/NDP; HTTP/1.1 server with a health endpoint; HTTP/2 framing; QUIC/HTTP3 framing without cryptography (refuses to connect) | library only, except HTTP/2 framing for audit export |
| 1 | `smallaios-ipc` | Zenoh-inspired pub/sub messaging inside the process | library only |
| 1 | `smallaios-posix` | Small POSIX compatibility layer | library only |
| 1 | `smallaios-fs` | squashfs, F2FS and littlefs | library only |
| 1 | `smallaios-usb` | USB core, xHCI host controller, gadget | library only |
| 1 | `smallaios-auth` | Accounts, roles, login | works with feature `audit-export` (management console) |
| 1 | `smallaios-mgmt` | Configuration model, audit ring | works with feature `audit-export` |
| 1 | `smallaios-audit-export` | immudb client for the audit log | works with feature `audit-export` |
| 1 | `smallaios-tls-client` | TLS 1.3 client over TCP | works with feature `audit-export` |
| 2 | `smallaios-arch-x86_64` | Boot, GDT, interrupts, paging, syscall entry | built, no recorded boot |
| 2 | `smallaios-arch-aarch64` | Boot, exception vectors, GICv2/v3, timer tick, UEFI entry, Tegra X1 display and PCIe | works under QEMU and on Jetson Orin NX; see above for the Jetson Nano |
| 2 | `smallaios-arch-riscv64` | Boot, SBI, PLIC, CLINT, traps, paging | works under QEMU |
| 2 | `smallaios-arch-nvidia` | GPU device model, Tegra X1 GPU power-up. The CUDA code that works is in `onnx-rt/src/cuda/` | library only |
| 2 | `smallaios-arch-apple` | Apple Metal back end (macOS only) | library only |
| 2 | `smallaios-arch-amd` | AMD RDNA/CDNA device model | library only |
| 2 | `smallaios-arch-intel-gpu` | Intel Xe device model | library only |
| 2 | `smallaios-peripheral` | I2C, SPI, GPIO, UART, CSI camera, I2S audio | library only |
| 2 | `smallaios-bus` | CAN, ARINC 429/664, MIL-STD-1553, SpaceWire, CCSDS, DDS | library only; the container starts it with a stand-in controller |
| 2 | `smallaios-sdr` | Software-defined radio: HackRF One, ADALM-Pluto | library only |
| 3 | `smallaios-container` | HTTP server, model loading, chat, health checks, metrics (loaded models and inference requests) | works |
| 3 | `smallaios-bench` | Benchmarks | developer use |

## DSM Evidence

Design Structure Matrix (DSM) of the workspace, made with `just dsm-analyze` on 2026-12-30 from `Cargo.toml`. Run it again before you quote a number. Counting rules: normal dependencies including optional ones, no dev-dependencies, the two developer tools included.

- **Fan-in:** number of crates that depend on this crate.
- **Fan-out:** number of crates this crate depends on.
- **Propagation cost:** share of the workspace that a change can reach, directly or through other crates, the crate itself included.

| Crate | Layer | Fan-In | Fan-Out | Propagation Cost |
|-------|-------|--------|---------|------------------|
| `security` | 0 | 11 | 0 | 86% |
| `sched-types` | 0 | 2 | 0 | 82% |
| `kernel` | 0 | 20 | 2 | 79% |
| `compute` | 0 | 5 | 0 | 36% |
| `auth` | 1 | 3 | 2 | 25% |
| `arch-nvidia` | 2 | 3 | 2 | 21% |
| `arch-apple` | 2 | 1 | 1 | 21% |
| `onnx-rt` | 1 | 4 | 6 | 18% |
| `fs` | 1 | 3 | 3 | 18% |
| `audit-export` | 1 | 1 | 1 | 7% |
| `bus` | 2 | 1 | 1 | 7% |
| `ipc` | 1 | 1 | 3 | 7% |
| `mgmt` | 1 | 1 | 3 | 7% |
| `net` | 1 | 1 | 2 | 7% |
| `posix` | 1 | 1 | 2 | 7% |
| `tls-client` | 1 | 1 | 2 | 7% |
| `usb` | 1 | 1 | 1 | 7% |
| `arch-aarch64` | 2 | 0 | 4 | 4% |
| `arch-amd` | 2 | 0 | 2 | 4% |
| `arch-intel-gpu` | 2 | 0 | 2 | 4% |
| `arch-riscv64` | 2 | 0 | 1 | 4% |
| `arch-x86_64` | 2 | 0 | 2 | 4% |
| `bench` | 3 | 0 | 1 | 4% |
| `container` | 3 | 0 | 12 | 4% |
| `coverage-probe` | tool | 0 | 1 | 4% |
| `peripheral` | 2 | 0 | 2 | 4% |
| `sdr` | 2 | 0 | 2 | 4% |
| `xtask` | tool | 0 | 0 | 4% |

The tool keeps its own list of layers (`fn layer` in `tools/dsm/src/main.rs`). That list puts every crate it does not know into Layer 2, among them `compute`, `sched-types`, `auth`, `mgmt` and `fs`. Most of the "layering violations" it prints come from this. The layers in this table are those of this document.

### Key DSM Observations

- **Hub crate:** `kernel` has the highest fan-in. This is intended: it holds the foundation (memory, timer, syscalls).
- **High propagation risk:** `security` and `sched-types` reach most of the workspace, because `kernel` depends on them.
- **Clean leaf layer:** Layer 2 crates have a low fan-in, so hardware changes stay local.
- **One integration point:** `container` has the highest fan-out. The bare-metal kernels are programs of their own beside it.

## Design Rationale

### Unikernel Architecture

On bare metal, SmallAIOS runs in a single address space with no kernel/user mode split. This eliminates context switch overhead and IPC marshalling costs that would add latency to inference hot paths. The tradeoff — no process isolation — is acceptable because the system runs a single workload (ONNX inference) and is designed to use capability-based security instead of address space isolation. No kernel starts the capability system yet. In a container, SmallAIOS is a normal Linux process.

### Cooperative Scheduling

The scheduler is cooperative, not preemptive. Today it is library only: no kernel starts it, and the container runs each request to its end on one thread. By design, tasks yield at ONNX operator boundaries (after each Conv, MatMul, Relu, etc.). This avoids the overhead and complexity of preemption (saving/restoring SIMD/GPU state mid-operator) while providing natural scheduling points that align with the inference workload.

### `#![no_std]` Throughout

The library crates are `#![no_std]`; `onnx-rt` uses `std` only with its feature `std`. The container program and the developer tools use `std`. This enables bare-metal deployment on x86-64, ARM64, and RISC-V without a host OS. The same crates also compile for musl targets for container deployment, giving a single codebase for both deployment modes.

### Size Goals

- **<8 MB base kernel:** Fits in embedded flash/SRAM. Achieved via `opt-level = "z"`, LTO, and single codegen unit.
- **<15 MB container image:** Built `FROM scratch` with static musl binary. CI checks the limit for the kernel binaries (job "Image Size Check"); this document quotes no measured size.
- **<50 ms container boot (goal, not measured here):** No init system, no dynamic linking, no filesystem setup. Boot straight to inference.

### Post-Quantum Cryptography by Default

This is a design goal. The `security` crate contains ML-KEM-768 (key encapsulation) and ML-DSA-65 (signatures) alongside X25519 and Ed25519, and its `pqc-hybrid` feature is on by default.

State today:

- **Works, off by default:** the outbound TLS 1.3 client (`tls-client`) can use X25519 with ML-KEM-768 (`require_pqc = true`). CI tests it against the TLS server of the Go library.
- **Library only:** ML-DSA-65 signature checks (`fs`, `security`). No program calls them.
- **Refused:** QUIC in `net/src/quic/`. It has no key derivation, packet encryption or transcript hash, so it returns an error.
- **No protection for inbound traffic:** the container serves plain HTTP.
- **Limits:** ML-KEM-768 and ML-DSA-65 pass the official NIST and Wycheproof vectors, but are not FIPS validated. They are below the CNSA 2.0 parameter sets (ML-KEM-1024, ML-DSA-87); `pqc-cnsa2-migration-v1` plans the larger ones.

### DO-178C DAL A Compliance Target

Safety-critical aviation certification requires MC/DC 100% coverage on critical paths, formal verification (CI runs <!--count:tla-models-->24<!--/count--> TLA+ and <!--count:spin-models-->7<!--/count--> SPIN/Promela models), and traceability from requirements to tests. The `formal-gate` feature flag enables compile-time formal verification checks. This is a design target, not yet achieved.

## Dependency Rules

### Layer Rules

1. **Downward only:** A crate at Layer N may depend on crates at Layer N or below.
2. **No upward dependencies:** Layer 0 crates never depend on Layer 1+. Layer 1 crates never depend on Layer 2+, with one accepted exception: `onnx-rt` may use the GPU crates `arch-nvidia` and `arch-apple`, both optional.
3. **Same-layer allowed:** Crates within the same layer may depend on each other (e.g., `kernel` → `security` within Layer 0).
4. **Dev-dependencies exempt:** Test-only dependencies may cross layers in any direction. These are not compiled into production builds.

### Specific Dependency Edges

All production dependencies, from the `Cargo.toml` files. `(opt)` marks an optional dependency that needs a Cargo feature.

```
Layer 0:
  kernel → sched-types, security
  security → none
  compute → none
  sched-types → none

Layer 1:
  onnx-rt → kernel, sched-types, arch-apple (opt), arch-nvidia (opt), compute (opt), security (opt)
  net → kernel, security
  ipc → kernel, security, onnx-rt (opt)
  posix → kernel, fs (opt)
  fs → auth, kernel, security
  usb → kernel
  auth → kernel, security
  mgmt → auth, kernel, security
  audit-export → security
  tls-client → kernel, security

Layer 2:
  arch-x86_64 → kernel, fs (opt)
  arch-aarch64 → kernel, arch-nvidia (opt), fs (opt), onnx-rt (opt)
  arch-riscv64 → kernel
  arch-nvidia → compute, kernel
  arch-apple → compute
  arch-amd → compute, kernel
  arch-intel-gpu → compute, kernel
  peripheral → kernel, security
  bus → kernel
  sdr → kernel, usb

Layer 3:
  container → bus, ipc, kernel, net, onnx-rt, posix, security, arch-nvidia (opt), audit-export (opt), auth (opt), mgmt (opt), tls-client (opt)
  bench → kernel

Tools:
  coverage-probe → onnx-rt
  xtask → none

Accepted upward edge:
  onnx-rt (L1) → arch-nvidia, arch-apple (L2), both optional
```

### Enforcement

- **Cargo workspace:** The `Cargo.toml` dependency graph is the source of truth. Any new dependency edge is visible in PR diffs.
- **`scripts/check-cycles.sh`:** Runs in CI and fails when crates depend on each other in a circle. `just arch-check` looks for cycles between the modules of a crate.
- **Code review:** Layer violations are flagged during review. A crate's layer is documented in this file.

## Acyclicity Guarantee

### Zero Production Cycles

The production dependency graph (normal + build dependencies) contains **zero cycles**. This is verified by `scripts/check-cycles.sh` and is structurally enforced by the layered architecture: since dependencies only flow downward (Layer 3 → 2 → 1 → 0), cycles cannot form across layers. The one upward edge, `onnx-rt` to the GPU crates, closes no cycle either, because those crates depend on Layer 0 only. Within Layer 0, `kernel` depends on `security` and `sched-types`, which depend on no other crate.

### Benign Dev-Dependency Cycle

One dev-dependency cycle exists and is intentional:

```
security ──[dev-dep]──▶ net ──[normal]──▶ kernel ──[normal]──▶ security
```

`security` has a dev-dependency on `net` for integration testing (a test that QUIC in `net` refuses to run, next to tests of the real primitives). This creates a cycle in the full dependency graph but **not** in the production graph. Cargo handles this correctly — dev-dependencies are only compiled for `cargo test` of that specific crate and are never included in release builds.

### Enforcement Mechanism

- **CI check:** the job "Cyclic Dependency Check" fails if a production cycle is introduced. It is not a required check, so it does not block a merge.
- **Cargo itself:** Cargo forbids cycles in normal dependencies at the workspace level. A PR that introduces a production cycle will fail `cargo check`.
- **Structural guarantee:** The 4-layer model makes cycles structurally unlikely. A cycle would require a lower-layer crate to depend on a higher-layer crate, which violates the documented dependency rules and would be caught in review.

## GPU Residency: Hybrid Inference Path

The CUDA execution provider supports two operator-routing modes,
selectable per-session via `SessionConfig::gpu_residency`:

- `GpuResidency::OpByOp` (default) — each GPU-eligible op copies its
  inputs to device, runs, and copies the output back to host before
  the next op starts.
- `GpuResidency::Hybrid` — per-tensor location tracking keeps
  intermediate activations device-resident across consecutive
  GPU-supported ops, eliminating the round-trip.

### Value-location tracking

Inside the hybrid executor (`onnx-rt/src/executor_hybrid.rs`), the
tensor value map binds each named graph value to one of two states:

```rust
enum ValueLocation {
    Host(Tensor),
    Device(Arc<DeviceTensor>),
}
```

A name lives on exactly one side at any moment, never both.
`Arc<DeviceTensor>` lets branching graphs (one tensor feeding
multiple consumers) share a device buffer without device→device
memcpy.

### Dispatch decision

For each node:

1. Examine the first input's residency to determine its current dtype.
2. Consult `gpu_op_supported(op_type, dtype)` — a table covering
   `Conv`, `Gemm`, `MatMul`, `BatchNormalization`, `Relu`, `Clip`,
   `MaxPool`, `AveragePool`, `GlobalAveragePool`, and `Add` for
   `Float` / `BFloat16` inputs.
3. If supported, ensure all inputs are on device (uploading any
   host-resident input via `cudaMemcpyHostToDevice`), call the
   device-side kernel via `try_gpu_dispatch`, and store the output
   as `ValueLocation::Device`.
4. Otherwise, ensure all inputs are on host (copying device-resident
   ones back via `cudaMemcpyDeviceToHost`), run the existing CPU
   dispatcher, and store the output as `ValueLocation::Host`.
5. The next op picks up from whichever residency its inputs hold.
   The hybrid path never collapses to all-CPU after the first CPU op
   — subsequent GPU-eligible ops still dispatch to GPU.

### Boundary memcpys

Memcpys happen at exactly four moments:

- **Graph input → first GPU op.** A user-provided host tensor is
  uploaded the first time a GPU op consumes it.
- **CPU op → next GPU op.** A CPU op's host output is uploaded when
  the next GPU op needs it.
- **GPU op → next CPU op.** A device-resident value is downloaded to
  host before the CPU op runs.
- **Graph output.** Any device-resident graph output is downloaded to
  host before being returned to the caller.

Steady-state vision-graph inference (e.g. ResNet-50) does **zero**
intermediate device→host copies in hybrid mode — only the input and
the final classifier output cross the boundary.

### Initializer caching

Initializers (model weights, BN parameters, etc.) are uploaded to
device exactly once per session via
`Session::device_initializer_cache`, lazy-populated on the first
hybrid-mode `run()` call. The cache stores
`Arc<DeviceTensor>` keyed by tensor name; the executor's value map
populates initializer entries by `Arc::clone`-ing from the cache,
which is a refcount bump rather than a buffer copy. This avoids
re-decoding `TensorProto` bytes and re-uploading all weights on every
inference.

For ResNet-50 v2 (~25 M parameters), this saves ~100 MB of
host→device transfers per inference and pushed the measured
end-to-end speedup from ~111× to ~419× (see
`docs/benchmarks/arm64-gpu-cpu-vs-gpu.md`).

### Opt-in rollout

`GpuResidency::OpByOp` remains the default for backward compatibility.
Users opt into the hybrid path by setting
`SessionConfig::gpu_residency = GpuResidency::Hybrid` at session
creation time. The runtime falls back to `OpByOp` cleanly if no CUDA
runtime is attached.

### Limitations

- BFloat16 path is wired but less tested than Float32; the bench
  numbers in the cited doc are FP32/TF32.
- Operators not in the `gpu_op_supported` table (Reshape, Concat,
  Gather, Cast, Shape, Unsqueeze, Dropout, etc.) always run on CPU.
  Their outputs are typically tiny shape-path tensors and the boundary
  memcpy is cheap.
- A device-side bias-add kernel is implemented for `Conv`; other ops
  do not support an in-graph bias (model authors typically lift bias
  into a separate `Add` node, which itself dispatches to GPU).
- Without the multi-stream mode described below, every cuDNN call is
  fully synchronous.

### CUDA Graph Capture (cuda-graphs-v1)

Layered on top of the hybrid path, `SessionConfig::cuda_graph =
CudaGraphMode::Capture` enables CUDA Graph capture / replay. The
hybrid executor's per-op dispatch loop pays ~10–50 µs of host-side
launch overhead per cuDNN / cuBLAS call. With ~170 ops per ResNet-50
inference that's ~5 ms of pure overhead per run. Graph capture
collapses N kernel launches into a single `cudaGraphLaunch` call.

**How it works:**

1. **First inference (cache miss).** Runs the existing per-op path
   to produce a correct output, then attempts to capture the same op
   sequence on a dedicated CUDA stream. The capture path:
   - allocates persistent input `DeviceTensor`s and pre-loads the
     user inputs (so the first replay reproduces the per-op output)
   - binds cuDNN + cuBLAS handles to the capture stream via
     `cudnnSetStream` / `cublasSetStream_v2`
   - wraps the dispatch loop in `cudaStreamBeginCapture` /
     `cudaStreamEndCapture`
   - calls `cudaGraphInstantiate` to build the executable graph
   - stores the graph + persistent buffers + every intermediate
     `DeviceTensor` (so the captured pointers stay live for replay)
     in a per-Session `CudaGraphCache` keyed by input
     `(shape, dtype)` tuple.
2. **Subsequent inferences (cache hit).** `try_replay` does
   `cudaMemcpyAsync` of the new user input into the persistent input
   buffer, calls `cudaGraphLaunch`, syncs, and `cudaMemcpyAsync`s
   outputs back to host. One host call replaces ~170.
3. **Cache invalidation.** A new input shape produces a new
   `GraphKey`, missing the cache and triggering a re-capture for
   that shape. Multiple shapes can coexist in the cache (e.g.
   batch 1, 4, 16, 64 each get their own captured graph).
4. **Disable on thrash.** After 32 inferences, if rebuilds exceed
   1% of inferences, the cache disables itself for the remaining
   Session lifetime — capturing and discarding is slower than just
   running per-op.
5. **Graceful fallback.** Capture / instantiation / replay failures
   never propagate. They log a single warning, evict the bad entry
   (replay) or mark the cache disabled (capture), and fall through
   to per-op execution. Only actual op failures (e.g. cuDNN
   `BAD_PARAM`) surface as `SessionError`.

The cache lives in `Session::cuda_graph_cache: RefCell<Option<...>>`,
lazily created on the first capture-mode run. `CudaGraphMode::Off`
(the default) is a complete no-op — byte-for-byte identical to the
hybrid path before this change.

**Targets:** ≥1.5× ResNet-50 over hybrid alone (~33 ms → ~22 ms),
≥1.2× on MLP / SqueezeNet / MobileNetV2. Output `max_abs_diff`
between capture and per-op modes ≤ 1e-4 (same compute, just
different launch mechanism). See
`onnx-rt/tests/bench_vision_models.rs` for the
`*_hybrid_with_graph` benchmark variants.

### Multi-Stream Overlap (async-multistream-v1)

Layered on top of the hybrid + graph-capture path,
`SessionConfig::stream_config = StreamConfig::Overlap {
transfer_streams }` allocates a per-Session [`StreamPool`] holding:

* one **compute** stream for cuDNN / cuBLAS / `cudaGraphLaunch`
* `transfer_streams` **H2D** streams for asynchronous host→device
  input upload
* `transfer_streams` **D2H** streams for asynchronous device→host
  output download
* a small reusable [`Event`] pool

`transfer_streams` is capped at 2 (`Session::ensure_stream_pool`
returns `SessionError::InvalidConfig` if exceeded). Beyond ~2
transfer streams, contention on the PCIe / NVLink fabric eats the
overlap window.

**How it composes with capture (cuda-graphs-v1):**

The capture path is unchanged — it always captures on the cache's
internal capture stream so the resulting `cudaGraph_t` is
stream-agnostic. The replay path (`try_replay`) is what changes:

1. **H2D phase.** `cudaMemcpyAsync` the new inputs into the
   persistent input buffers on `pool.h2d[0]`.
2. **Cross-stream gate.** `cudaEventRecord` on `pool.h2d[0]`,
   `cudaStreamWaitEvent` on `pool.compute` — the compute stream
   queues a barrier waiting for the H2D event without the host
   blocking.
3. **Compute phase.** `cudaGraphLaunch` on `pool.compute`. The
   captured kernel sequence runs there, fed by the input pointers
   the H2D just filled.
4. **Cross-stream gate.** `cudaEventRecord` on `pool.compute`,
   `cudaStreamWaitEvent` on `pool.d2h[0]`.
5. **D2H phase.** `cudaMemcpyAsync` the persistent output buffers
   to host on `pool.d2h[0]`.
6. **One host sync.** `cudaStreamSynchronize(pool.d2h[0])` blocks
   the calling thread once at the end. The H2D, compute, and D2H
   for the *next* inference can already be in flight on different
   streams while this sync is waiting.

`StreamConfig::SingleStream` (the default) is a complete no-op —
every memcpy and kernel still goes to the cache's capture stream
(or the default stream when capture is also off), preserving the
exact byte-for-byte output of every previous mode.

**Targets:** ≥1.3× throughput vs single-stream on B=1 ResNet-50
serving loops; ≥1.5× combined with graph capture. Single-request
latency must not regress more than 5% under `Overlap`. See
`onnx-rt/tests/bench_vision_models.rs` once the multi-stream
bench variants land alongside the dynamic-batching change.

**Limitations:**

* The per-op (no-graph) path does not currently route through the
  pool — there's no clean wiring point because each op allocates
  intermediate device buffers via synchronous `cudaMalloc`. Pair
  `Overlap` with `CudaGraphMode::Capture` to see speedup.
* Sessions running multiple concurrent inference threads are
  outside scope — the pool is not yet thread-safe across `run`
  calls (use one Session per worker thread until that lands).

## Storage Layout & GPT Partition Type GUIDs

The `embedded-filesystem-v1` change establishes the on-disk
layout. SmallAIOS-specific partitions use registered type GUIDs so
external tooling (`gdisk`, `parted`, `lsblk`) can identify them
without colliding with any existing GUID in the public registry.

### v1 Partition Layout

| Idx | Type GUID                              | Size      | Purpose                                    |
|----:|----------------------------------------|-----------|--------------------------------------------|
|   1 | `C12A7328-F81F-11D2-BA4B-00A0C93EC93B` | 256 MiB   | UEFI ESP — bootloader + kernel image       |
|   2 | `A3F7C2E0-FACE-4FFF-AAAA-000000000001` | ~4 GiB    | SmallAIOS squashfs `/models/` slot A       |
|   3 | `A3F7C2E0-FACE-4FFF-AAAA-000000000002` | ~4 GiB    | SmallAIOS squashfs `/models/` slot B       |
|   4 | `8DA63339-0007-60C0-C436-083AC8230908` | remainder | Linux F2FS `/data/`                        |
|   5 | `A3F7C2E0-FACE-4FFF-BBBB-000000000000` | 8 MiB     | SmallAIOS A/B boot config (double-buffer)  |

Partitions 2 and 3 are equal-size and swappable per the A/B update
mechanism. The active slot is selected at boot via partition 5
(see `embedded-filesystem-v1`'s `fs-ab-boot` capability) and a
mirrored UEFI variable when available.

### SmallAIOS-registered GUID prefix

All SmallAIOS-specific partition type GUIDs share the prefix
`A3F7C2E0-FACE-4FFF-`, with a discriminator nibble identifying the
purpose:

| Nibble pattern   | Purpose                                      | Owning change                |
|------------------|----------------------------------------------|------------------------------|
| `AAAA-000000000001` | squashfs `/models/` slot A                | `embedded-filesystem-v1`     |
| `AAAA-000000000002` | squashfs `/models/` slot B                | `embedded-filesystem-v1`     |
| `BBBB-000000000000` | A/B boot config double-buffer             | `embedded-filesystem-v1`     |
| `CCCC-000000000001` | _reserved_ — overlay upper-layer partition (if ever split off `/data/`) | `embedded-overlay-v1` (deferred) |
| `DDDD-000000000001` | _reserved_ — raw-flash littlefs partition | `embedded-flash-fs-v1`       |

The `CCCC-...` and `DDDD-...` slots are pre-reserved here so the
overlay and flash-fs implementation phases can use them without
re-litigating the prefix scheme. v1 of overlay places its upper
layer as a subdir under `/data/` rather than its own partition;
the `CCCC` GUID is held in case a future v2 splits it out.

### Writable filesystem alternatives

| Target class                         | Writable FS         | Mount point  |
|--------------------------------------|---------------------|--------------|
| Block-device (eMMC, NVMe, SATA)      | F2FS (Linux 6.6)    | `/data/`     |
| Raw-flash MCU/FPGA (NOR via QSPI, NAND via ONFI) | littlefs v2.x | `/flash/` |

Targets MAY support both simultaneously (e.g., an embedded ARM
SoC with eMMC for bulk plus QSPI NOR for secure config). When
both are present, `/data/auth/shadow` lives on `/data/` (F2FS) and
the small-config `/flash/` is a separate read-write surface.

### Syscall numbering reservation

The `wave0-scaffolding-stubs` change reserved syscall numbers
ahead of implementation so the four management/filesystem changes
can land their phase PRs without colliding on `kernel/src/syscall/mod.rs`:

| Range          | Category | Owning change            | Status |
|----------------|----------|--------------------------|--------|
| 0x36–0x37      | ONNX     | `embedded-overlay-v1`    | in the table (model_add, model_remove) |
| 0x57           | System   | `embedded-filesystem-v1` | in the table (boot_success) |
| 0x90–0x95      | Auth (NEW) | `management-login-v1`  | in the table (login, logout, change_password, create_user, whoami, totp_setup) |
| 0x96–0x9F      | Auth     | future                   | reserved for additional auth syscalls |

`SYSCALL_TABLE_SIZE` was bumped from `0x90` to `0xA0` to cover the
new Auth category.
