# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project Overview

SmallAIOS is a minimal, secure, Rust-based OS kernel purpose-built for AI inference workloads. Goal: boot directly to ONNX inference with a small syscall interface (<!--count:syscalls-->73<!--/count--> numbers defined, some handlers are stubs; Linux has ~450). Today inference runs in the container; the AArch64 and RISC-V kernels boot but serve no model, and the x86-64 kernel builds but has no recorded boot. Targets x86-64, ARM64, and RISC-V. Deploys as either a container (Docker/K8s) or bare-metal/VM via QEMU.

**Current state:** Prototype phase — ~9,300 test executions passing across the CI matrix (`just test-all`, 2026-07-03; 6,917 in the default group, the rest in feature-gated groups that were dark before `ci-test-gates-v1`). Networking library (IPv4/IPv6/TCP/ARP/NDP), protobuf parser, ONNX runtime with <!--count:onnx-operators-->136<!--/count--> operators, crypto library (SHA-3, AES-256-GCM, Ed25519, X25519; ML-KEM-768 and ML-DSA-65 with the limits below), capability system. **Security limits:** the container serves plain HTTP without login (no TLS server); QUIC/HTTP3 in `net`, DDS security in `bus`, TLS in `ipc`, policy blobs, checkpoint and model signatures have no working cryptography and **return an error** (`security-honest-refusal-v1`); never make such code report success; the real TLS 1.3 is the outbound client in `tls-client`; ML-KEM-768 and ML-DSA-65 pass the official NIST and Wycheproof vectors (`docs/crypto-validation.md`) but are not FIPS validated and are below CNSA 2.0 (larger sets are planned in `pqc-cnsa2-migration-v1`); ML-DSA needs more stack than the 64 KiB kernel stack, so no kernel path may call it. Every use of cryptography is listed in `docs/crypto-inventory.md`; update it with the code. Per-control status: `docs/security/nist-800-53-ssp.md`. NVIDIA CUDA container path validated on Jetson Orin NX (compute 8.7) via `Dockerfile.jetson` — cuDNN-backed Conv, cuBLAS-backed GEMM, captured CUDA Graphs, multi-stream overlap. AMD and Intel GPU crates remain architectural stubs. Jetson Orin **unikernel** path: Phase 1 (`unikernel-orin-bringup-v1`) lands a KVM-on-L4T smoke-test workflow — `just run-jetson-kvm SSH_HOST=user@orin` cross-builds the AArch64 kernel from any host and boots it under `qemu-system-aarch64 -accel kvm -cpu host` on the Orin's Cortex-A78AE cores; CI gate `aarch64-qemu-smoke` validates the same path under TCG. Phase 2 (Tegra234 UEFI boot) is in progress — ExitBootServices → `kernel_main` handoff verified on Orin NX hardware, GICv3 driver extracted and feature-gated, OVMF QEMU smoke job in CI. The AArch64 exception vectors and a 1000 Hz Generic Timer tick run under QEMU (`aarch64-qemu-smoke`, `aarch64-uefi-tick-smoke`) and on Orin NX hardware, where the UEFI build exits boot services and drops from EL2 to EL1 (2026-12-27); the longest run on the board is 64 minutes, attended (2026-12-28). The Orin kernel runs the fan at full speed, watches the temperature and shows a boot screen (#295), and with feature `llm` Granite answers one prompt on one CPU core without Linux (#296, `docs/benchmarks/granite-orin-bare-metal.md`). With feature `orin-gpu` a GPU driver of our own does the matrix products of that answer (#301, `docs/benchmarks/granite-orin-ga10b.md`); it needs NVIDIA's signed GPU firmware and our compiled GPU kernels on the stick, and neither is in the repository.

## Build Commands

Requires Rust nightly (pinned in `rust-toolchain.toml`). Uses `just` as the task runner wrapping Cargo commands. Run `just --list` to see all available recipes.

```bash
# Container mode (library OS)
just build-container-x86    # x86_64-unknown-linux-musl
just build-container-arm    # aarch64-unknown-linux-musl

# Kernel mode (VM/bare metal)
just build-kernel-x86       # x86_64-unknown-none
just build-kernel-arm       # aarch64-unknown-none

# Testing — crate/feature groups are single-sourced in ci/test-matrix.toml
just test                   # default test group (mirrors the CI "Unit Tests" gate)
just test-all               # every host-compatible group (incl. feature-gated suites)
just test-group fs-features # one named group; `just test-matrix` lists groups + floors
just clippy                 # cargo clippy -- -D warnings (matrix-derived crate list)
just fmt                    # cargo fmt
just fmt-check              # cargo fmt -- --check

# QEMU
just run-x86                # Start in QEMU x86-64 (no recorded boot, see docs/local-testing.md)
just run-arm                # Boot in QEMU ARM64

# Docker
just docker-build               # Multi-arch container build (CPU, slim, ~1 MB)
just docker-build-gpu           # x86 + discrete GPU (Dockerfile.cuda, ~3 GB)
just docker-build-jetson        # Jetson Orin full JetPack base (Dockerfile.jetson, ~10 GB)
just docker-build-jetson-slim   # Jetson Orin slim (Dockerfile.jetson.slim, ~4 GB)
just docker-local-jetson        # docker compose --profile jetson up --build
just docker-local-jetson-slim   # docker compose --profile jetson-slim up --build
just test-jetson-gpu            # End-to-end Jetson smoke test (full base; must run on Jetson)
just test-jetson-gpu slim       # End-to-end smoke test against the slim variant

# Dependency analysis (requires cargo-depgraph, cargo-modules, graphviz)
just depgraph               # Crate-level DOT/SVG dependency graph
just modgraph               # Module-level graphs for all host crates
just modgraph smallaios-kernel  # Single crate module graph
just arch-check             # Module-level acyclicity check
just dsm                    # DSM adjacency matrix (JSON + CSV)
just dsm-analyze            # DSM + propagation cost, fan-in/out, clusters
just arch                   # All of the above

# Release (requires cargo-release)
just release-dry-run 0.3.0  # preview: version in every crate
just release 0.3.0          # set the version and commit; no tag, no push
just changelog 0.3.0        # write that version's section into CHANGELOG.md
```

### Dev Tool Dependencies

```bash
# Required
rustup toolchain install nightly-2026-02-01
cargo install just --locked                          # task runner

# Pre-commit hooks (run once after clone)
just setup-hooks

# Safety-critical tooling (recommended)
cargo install cargo-audit --locked                   # CVE vulnerability check
cargo install cargo-geiger --locked                  # unsafe code audit
cargo install cargo-deny --locked                    # supply chain security
cargo install cargo-semver-checks --locked           # API breakage detection
cargo install cargo-vet --locked                     # dependency review audit trail
cargo install cargo-careful --locked                 # extra UB detection
cargo install cargo-llvm-cov --locked                # coverage threshold gate

# Optional analysis tools
cargo install cargo-depgraph --locked                # crate-level dependency graphs
cargo install cargo-modules --version 0.26.0 --locked  # module graphs (0.27.0 needs a newer nightly than rust-toolchain.toml)
sudo apt install graphviz                            # SVG graph rendering
```

### Pre-Commit Hooks

Git hooks at `.githooks/pre-commit` run before each commit:
1. `cargo fmt --check` — formatting (blocking)
2. `cargo clippy -D warnings` — lint (blocking)
3. `cargo-geiger` — unsafe code audit (advisory)
4. `cargo-audit` — CVE vulnerability check (advisory)
5. `cargo-semver-checks` — API breakage detection (advisory)
6. Dependency cycle check (blocking, on Cargo.toml changes)
7. Module acyclicity check (advisory)

Install with `just setup-hooks`. Run manually with `just check` (quick) or `just audit` (full safety audit).

## Workspace Architecture

Rust workspace with <!--count:workspace-members-->28<!--/count--> members: <!--count:product-crates-->26<!--/count--> SmallAIOS crates (the four layers below, mostly `#![no_std]`) and <!--count:tool-crates-->2<!--/count--> developer tools outside the layers (`tools/coverage-probe`, `xtask`). Edition 2021. Strict 4-layer acyclic dependency model (see `docs/architecture.md` for full details):

```
Layer 3 — Integration:  container, bench
Layer 2 — HAL/Drivers:  arch/{x86_64,aarch64,riscv64,nvidia,intel_gpu,amd,apple}, peripheral, bus, sdr
Layer 1 — Core Services: net, ipc, posix, onnx-rt, usb, auth, mgmt, fs, audit-export, tls-client
Layer 0 — Foundation:    kernel → security, compute, sched-types
```

**Dependency rules:** Higher layers depend on same or lower layers only. Zero production-dependency cycles. The DSM analysis tool (`tools/dsm/`) computes propagation cost, fan-in/out, coupling clusters, and layering violations from `build/analysis/dsm-matrix.json`.

```
just dsm-analyze    # Generate DSM + run analysis
just arch-check     # Module-level acyclicity check
just arch           # Full dependency analysis suite
```

## Key Design Decisions

- **Unikernel** — single address space, no microkernel IPC overhead
- **Cooperative async scheduling** — yields at ONNX operator boundaries (see `docs/scheduling-model.md` for POSIX/RTOS alignment)
- **AMP multi-core** — Core 0 for System/IPC, Cores 1-N for inference data parallelism; no SMP
- **Clean-room ONNX runtime** — from-scratch `#![no_std]` Rust, no external C deps
- **Post-quantum crypto default** — ML-KEM-768 + ML-DSA-65 hybrid mode (design goal; today only the outbound TLS client can use ML-KEM-768, with `require_pqc = true`)
- **Clean-room crypto policy** — no C/C++ crypto libraries (cargo-deny enforced); every primitive must replay an official vector corpus; `docs/crypto-validation.md` lists the gaps
- **DO-178C DAL A compliance target** — MC/DC 100% coverage on safety-critical paths
- **Formal verification** — TLA+ (<!--count:tla-models-->24<!--/count--> protocol models run in CI, for concurrency/safety invariants)
- **Size goals** — <8 MB base, <15 MB container, <50ms container boot

## Build Configuration

- **Toolchain:** nightly-2026-02-01, components: rust-src, rustfmt, clippy, llvm-tools
- **Targets:** x86_64-unknown-none, aarch64-unknown-none, riscv64gc-unknown-none-elf, x86_64-unknown-linux-musl, aarch64-unknown-linux-musl
- **Release profile:** `opt-level = "z"`, LTO enabled, single codegen unit (size-optimized)
- **Linker scripts:** Custom per bare-metal target (see `.cargo/config.toml`)

## Versioning

**Semantic versioning** with conventional commits for PR titles.

- All workspace crates share a single version in `Cargo.toml` `[workspace.package]`
- PR titles must follow: `<type>[optional scope][!]: <description>`
- CI validates PR titles and auto-labels with `semver:major`, `semver:minor`, `semver:patch`, or `semver:none`

**Allowed types:** `feat`, `fix`, `docs`, `chore`, `ci`, `test`, `refactor`, `style`, `perf`, `build`, `revert`

**Bump rules (pre-1.0):**
| PR Title Pattern | Bump Level |
|-----------------|------------|
| `feat!:` or `fix!:` (breaking) | minor |
| `feat:` or `feat(scope):` | minor |
| `fix:`, `perf:`, `revert:` | patch |
| `docs:`, `chore:`, `ci:`, `test:`, `refactor:`, `style:`, `build:` | none |

**Scripts:**
- `./scripts/check-pr-semver.sh "<title>"` — validate and print bump level
- `./scripts/suggest-release-bump.sh` — scan commits since last tag, suggest aggregate bump level

### Releasing

The order is in `docs/release-runbook.md`; follow it step by step. In short:

1. **On a branch for `develop`:** set the version, write the changelog and the notes.
2. **Rehearsal:** `release.yml` started by hand builds and checks everything and publishes nothing.
3. **After the owner's go:** merge `develop` into `main` with a merge commit (never squashed) and set the tag on it by hand.
4. **The tag gives a draft,** if its commit is on `main`. The owner publishes it; only then the container image is built again and pushed, and `latest` moves unless the release is a pre-release or older than a published one.
5. **Merge `main` back into `develop`** with a merge commit.

```bash
./scripts/suggest-release-bump.sh   # on develop: suggested bump level
just release-dry-run 0.3.0          # preview
just release 0.3.0                  # version in every crate + Cargo.lock, one commit; no tag, no push
just changelog 0.3.0                # section 0.3.0 at the top of CHANGELOG.md (git-cliff)
python3 scripts/release_files.py notes --version 0.3.0   # version and notes are ready
gh workflow run release.yml --ref develop -f version=0.3.0 -f leave_out=nothing   # rehearsal
```

- **Version:** all <!--count:workspace-members-->28<!--/count--> workspace members share one version. [`cargo-release`](https://github.com/crate-ci/cargo-release) (`release.toml`) only sets it: it makes no tag, pushes nothing and runs no hook.
- **Notes:** `docs/releases/v<version>.md`, written by hand, is the text of the release. The words "to be confirmed" or the block "**Draft.**" mark a draft, and the workflow refuses it, as it refuses a relative link that leads to no file. `scripts/release_files.py release-text` turns the relative links into full links at the tag for the release page.
- **Files:** `ci/release-files.toml` is the one list. `scripts/release_files.py assemble` stops the workflow before a draft exists if a listed file, the notes or a test result is missing, and writes `SHA256SUMS`. A test result is written only from a log of `scripts/test_matrix.py` in which no group failed and every group of `ci/test-matrix.toml` for that runner passed; a skipped group stops it. `scripts/license_list.py` writes the licence list.
- **A tag is never moved or used twice.** A repair after the tag is the next patch version.

**Development dependencies for releases:** `git-cliff` (changelog generation), `cargo-release` (version management).

## Git Workflow

**Gitflow branching model:** feature branches -> `develop` -> `main`

- `main` — stable, release-ready code
- `develop` — integration branch for ongoing work
- Feature/fix branches merge into `develop` via PR
- `develop` merges into `main` for releases

### Branch Naming Convention

| Branch Type | Pattern | Example |
|-------------|---------|---------|
| Feature | `feature/<name>` | `feature/onnx-protobuf-parser` |
| Bug fix | `fix/<name>` | `fix/gemm-overflow` |
| OpenSpec change | `change/<openspec-change-name>` | `change/compute-abstraction-v1` |
| Release | `release/<version>` | `release/0.2.0` |
| Hotfix | `hotfix/<name>` | `hotfix/critical-boot-fix` |

Use `change/` for OpenSpec-tracked work. Use `feature/` or `fix/` for ad-hoc work not tracked by OpenSpec. All branches target `develop` except hotfixes (which target `main`).

### Worktrees

Each active branch gets its own worktree for parallel development. Worktrees live in `../SmallAIOS-Design-worktrees/`.

**Workflow:**
1. Create branch from `develop`: `git checkout -b change/<name> develop`
2. Create worktree: `git worktree add ../SmallAIOS-Design-worktrees/<name> change/<name>`
3. Work in the worktree, commit, push, create PR against `develop`
4. After merge, clean up: `git worktree remove ../SmallAIOS-Design-worktrees/<name> --force && git branch -D change/<name>`

## OpenSpec Changes

Active specs in `openspec/changes/`, archived specs in `openspec/changes/archive/` (with `YYYY-MM-DD-` date prefixes). Accepted specs in `openspec/specs/`; the original design of February 2026 is history in `docs/design-history/`. **`openspec/changes/` is the source of truth — this snapshot (2026-12-20) goes stale.**

A new change also needs a line in `openspec/roadmap.toml` (release, `later` or `unassigned`); `just roadmap-check` checks it and shows what a sync to the GitHub project would do. The flow is one way, see `docs/project-roadmap.md`. `just roadmap-sync` writes to the public repository: only on the owner's explicit request.

Implementation in flight (per each change's `tasks.md`):

| Change | Tasks | Focus |
|--------|-------|-------|
| `embedded-flash-fs-v1` | 32/71 | littlefs-compatible raw-NAND/NOR flash filesystem |
| `orin-thermal-fan-v1` | 36/41 | Orin without an operating system: temperature from the power controller, fan at full speed, power-off when hot |
| `orin-baremetal-llm-cpu-v1` | 18/26 | LLM roadmap M2 — a model read beside the kernel and one prompt answered on the Orin's CPU |
| `orin-ga10b-compute-v1` | 61/71 | LLM roadmap M3 — clean-room Orin GPU start in steps that `\gpu\step.txt` permits; every constant has a row in its `sources.md` |
| `orin-llm-speed-v1` | 15/100 | Speed on the Orin against llama.cpp on equal terms. **Run on the board and passed on 2027-01-01** with the stage file `\gpu\stage.txt`: T0 (read rates), T1 (read the module's power sensor against a limits table) and T2 (hold the memory at 2133 MHz: prompt 13.01, answer 10.62 tokens/s, one boot; `docs/benchmarks/granite-orin-speed.md`). T2 is the only stage that changes a rate in a board kernel. T3 to T5 (CPU and GPU clock to the rates of Linux's 15W mode) exist against stand-ins in QEMU only. S0 (`launch-times`, where an answer's time goes) is built and has not run on the board. Open owner decisions in its proposal.md |
| `unikernel-orin-bringup-v1` | 34/40 | Jetson Orin bare-metal boot — runs at EL1 with its own vectors and a 1000 Hz tick on Orin NX hardware, 10-minute run done; remaining: Phase 2 PR |
| `granite-cpu-inference-v1` | 27/27 | LLM roadmap M0 (model half) — IBM Granite on CPU: Granite graph builder, CPU safetensors sessions with KV cache, container wiring. **M0 demonstrated 2026-12-20** with `ibm-granite/granite-4.0-350m` (`docs/benchmarks/granite-cpu-m0.md`); ready for verify/archive |
| `llm-api-translation-v1` | 61/63 | LLM roadmap M0 (text/serving half) — `no_std` tokenizer, prompt templates, sampling, generation loop; OpenAI + Anthropic chat endpoints with SSE streaming; model memory budget. Remaining: Llama tokenizer reference test (gated model) and a real DistilGPT-2 ONNX generation test |
| `llm-operator-contract-v1` | 0/43 | LLM roadmap M1 — planned 2026-12-20, not started: contract of eight decoder kernels, one `ExecutionBackend` boundary in `compute`, scalar/NEON/RVV CPU kernels, 8-bit and 4-bit weights, conformance harness |
| `structural-coverage-v1` | 0/44 | Planned 2026-12-20, extended 2027-01-01, not started: condition-coverage measurement in CI, safety-critical scope manifest, MC/DC evidence method for the pinned toolchain (which has no MC/DC instrumentation), reviewed list of data and control couplings with a gate of its own |
| `riscv-granite-vector-v1` | 0/31 | Planned 2027-01-01 for v0.5.0, not started: Granite 350M on the RISC-V kernel in QEMU, first scalar, then RVV, 8-bit last; takes its kernels from `llm-operator-contract-v1` |
| `kr260-riscv-vector-v1` | 0/35 | Planned 2027-01-01 for v0.6.0, not started: a RISC-V core with an integer vector unit in the KR260's fabric runs SmallAIOS; the owner decided O1 to O6 on 2027-01-01; waits for the change above |
| `structured-logging-v1` | 0/54 | Planned 2027-01-01 for v0.5.0, not started: one log record with a fixed ring, shown as today's serial text, RFC 5424 syslog or JSON lines; sent over UDP, from the container also over TLS |
| `net-time-sync-v1` | 0/42 | Planned 2027-01-01 for v0.5.0, not started: a monotonic clock that nothing moves, a separate wall clock, and a small NTP client that is off unless configured |

~33 further changes sit at proposal stage (DO-178C DAL A / confidential-AI-edge roadmap, PRs #200–#204): boot-root-of-trust, op-tee-bridge, remote-attestation, confidential-compute, tegra-smmu-isolation, aarch64-mte-pac-hardening, ecc-scrubbing, deterministic-scheduling, watchdog-lockstep, dynamic-batching, llm-api-translation, the fpga-* series, and more — many gated on hardware access or prerequisite changes. 60 changes are archived (most recently the 2026-07-16 batch: `security-ecdsa-p256-v1`, `security-rsa-pss-v1`, `session-config-eager-validation-v1`, `crypto-validation-strategy-v1`, `ci-test-gates-v1` — main specs now carry `security-ecdsa-p256-verify`, `security-rsa-pss-verify`, `crypto-validation-policy`, `ci-test-matrix`).

**LLM roadmap (planned 2026-12-20):** M0 Granite answers a prompt on CPU in the container (the two changes above) → M1 `llm-operator-contract-v1` (one back-end boundary, NEON + RVV kernels, quantized weights) → M2 `orin-baremetal-llm-cpu-v1` (bare-metal Orin, CPU only) → M3 `orin-ga10b-compute-v1` (clean-room Orin GPU driver, no Linux CUDA stack) → later back ends (Tenstorrent Blackhole, FPGA NPU, custom RISC-V, first step planned in `riscv-granite-vector-v1` and `kr260-riscv-vector-v1`) behind the M1 boundary. M1 has full planning artifacts. M2 answered on the board on 2026-12-28 (`docs/benchmarks/granite-orin-bare-metal.md`). M3 is in flight: on 2026-12-31 Granite 350M answered on the bare Orin NX with all weight matrix products on the GPU at 306 MHz and the rest on the CPU, 8.49 tokens/s for the answer against 6.08 for the CPU alone, but slower for the prompt, 10.66 against 12.39 (`docs/benchmarks/granite-orin-ga10b.md`); power was not measured and the speed step is open.

Use OpenSpec skills to manage changes. Start a change with the `openspec-propose` skill (scaffolds the change and generates every artifact in one step) or step through it with `openspec-new-change` + `openspec-continue-change`; then `openspec-apply-change`, `openspec-verify-change`, `openspec-archive-change`. `openspec-update-change` revises an in-flight change's artifacts and keeps them coherent; `openspec-sync-specs` syncs delta specs into main specs without archiving; `openspec-bulk-archive-change` archives several completed changes at once. The workflow is: proposal → design → specs → tasks → implementation → verification → archive. Planning skills stop after writing artifacts; implementation starts only on an explicit apply request.

OpenSpec skills are **not stored in this repository**. Each machine installs them once, for every project, from the `openspec` CLI (2.5.0 as of 2027-01-01): `npm install -g @fission-ai/openspec@2.5.0`, then `openspec init --scope global --tools claude` (add other tool ids as needed), and `openspec update` after each CLI upgrade. They land in `~/.agents/skills/` with symlinks from `~/.claude/skills/`. Do not commit `.agents/skills/`, `.claude/skills/openspec*` or the retired `/opsx:*` command files. The workflow set is also a global CLI setting (`openspec config profile`); this project expects the full 12-workflow profile. Cloud sessions get the same install from their environment's setup script. Keep every machine on the same CLI version: a newer CLI can tighten `openspec validate` rules.

## CI/CD

GitHub Actions pipeline (`.github/workflows/ci.yml`) runs on pushes to `main` and `develop`, and on PRs targeting either branch.

Whether a job **blocks a merge** is decided by branch protection's required-status-check
list, not by anything in `ci.yml`. Verify with:

```bash
gh api repos/SmallAIOS/SmallAIOS/branches/develop/protection --jq '.required_status_checks.contexts[]'
```

Every job of `ci.yml` has one of four classes, and `scripts/check_ci_gates.py` (run in **Format
Check**) fails when a job has none or two:

1. **Mandatory** — in the `needs` of **Change Gates**. No ignored error is allowed in these jobs.
2. **Advisory** — the word "advisory" is in the job's name. Its errors are ignored on purpose.
3. **Not gated** — named in a `# not-gated: <job> -- <reason>` line above `change-gates`.
4. **Change Gates** itself.

**Enforced gates (required status checks on `develop`) — these block merge:**
- **Format Check** — `cargo fmt --check`, the OpenSpec layout, the logo files and the gate rules
- **Clippy Lint** — matrix-derived crate/feature set (`ci/test-matrix.toml`)
- **Unit Tests** — the `default` group, executed-test counts enforced (zero-test runs fail)
- **Unit Tests (formal-gate)**, **Unit Tests (verified-boot)** — feature-flag variants
- **Build x86-64 / AArch64 / RISC-V / Jetson Nano (Tegra X1) Kernel** — bare-metal targets
- **Docker Build (Local)** — container image build
- **Code Coverage** — `cargo-llvm-cov` uploaded to [Codecov](https://codecov.io)
- **SonarCloud Analysis** — static analysis via [SonarCloud](https://sonarcloud.io)
- **Image Size Check (<15 MB)** — binaries stay under budget; a missing kernel fails it
- **RISC-V QEMU Smoke Test** — boots the kernel in QEMU and reads the log for the banner and
  "Boot complete." (`scripts/check-riscv-boot.sh`). Repaired on 2026-12-31 and seen passing on a PC;
  before that the job was green although QEMU never started
- **TLA+ Formal Verification** — TLC on <!--count:tla-models-->24<!--/count--> formal models (`scripts/tla_verify.py`, list in
  `formal/models.toml`). A model that fails or reaches its 5-minute limit fails the job. The deadlock
  check is switched off for all models

`main` also requires **Semver PR Title Check**. Branch protection sets `strict: true` (branch must be
current before merge). It does **not** require approving reviews, and `enforce_admins` is off.

**Change Gates** — the one job that is meant to decide a merge. It runs with `always()` for pull
requests and pushes, and `scripts/judge_change_gates.py` fails it unless each of the 32 jobs in its
`needs` succeeded. A failed, cancelled or skipped job fails it; a job may be skipped only when its
own `if:` says that it does not run for the event. **It is not a required check yet** (owner task
1.10 of `release-v0-3-0-readiness-v1`), so today it reports and blocks nothing. Before it is made
required, a trial pull request with one failing mandatory job must show it red, not skipped.

**Mandatory through Change Gates, but not required checks themselves** — until Change Gates is
required, these fail the workflow run without stopping a merge:
- **Test Matrix Verify** — every workspace member classified in `ci/test-matrix.toml`
- **Unit Tests (\<group\>)** — fs-features, posix-features, tls-client, audit-export, tools,
  gpu-models, orin-gpu, net-http2, safetensors, crypto-vectors, arch-x86_64, orin-rates
- **Container Audit Export Feature Off / Runtime Off**, **ImmuDB Schema Pin**
- **Coverage Threshold (93%)** — `cargo-llvm-cov --fail-under-lines 93` (ratcheted from 80% on
  2026-07-16; 94.20% on 2026-12-31). The step is a pipe into `tee`; it can fail since `ci.yml` sets
  `defaults.run.shell: bash` (`bash -eo pipefail`)
- **Supply Chain Security (cargo-deny)** — license/advisory/ban checks
- **Cyclic Dependency Check** — no crate-level cycles
- **Semver PR Title Check** / **API Semver Check** — conventional-commit titles;
  `cargo-semver-checks`, judged by `scripts/judge_semver_report.py`: a breaking change needs `!`
  directly in front of the colon of the title, a crate that does not compile is red whatever the title
- **CUDA Feature Check** (with `safetensors`), **AArch64 QEMU Smoke Test**, **Docker Build (ARM64)**
- **NEON Kernel Tests**, **Contained Kernel Image Check**
- **Orin Rate Stages in QEMU** — `scripts/test-orin-rates.sh`: the stages of `orin-llm-speed-v1`
  against stand-ins, every request to the power controller compared word for word, one thing wrong
  per boot; its `--self-test` runs first
- **Orin Archive** — builds the release archive for the Jetson Orin NX with
  `scripts/orin_archive.py` (the release workflow calls the same script; `just orin-archive
  <version>` locally), unpacks it and fails if it holds anything but the kernel, a README and
  licences: no GPU firmware of NVIDIA, no compiled GPU kernel, no model
- **SPIN Model Verification** — <!--count:spin-models-->7<!--/count--> SPIN models (`scripts/spin_verify.py`). Two are verified; the
  other five fail and are named in `formal/known-failures.toml`. The job fails when the run and
  that list differ in either direction

**Not gated, and not advisory** — a failure is red, but outside Change Gates on purpose:
- **Unit Tests (arch-apple)** — own job `test-macos`; macOS machines are often not assigned. A
  release needs a green run for the released commit
- **Fuzz Testing** — a crash is real, but may be old
- **Crypto Checks** — origin of the test vectors, large SHA-3 vectors, divisions in the machine code of
  ML-KEM and ML-DSA, comparison with other libraries, TLS with the Go server. The owner decided on
  2026-12-31 that failed crypto checks warn for now
- **Miri UB Detection (\<crate\>)** — not on PRs: weekly schedule and manual runs only, one job
  per crate with a 2-hour limit. Tests too slow for Miri carry `#[cfg_attr(miri, ignore = "…")]`
- **Docker Build (GPU)** — weekly schedule and manual runs only
- **Docs Check**, **Build Documentation** (`docs.yml`, another workflow) — numbers, crate table and
  picture link against the source (`scripts/check_docs_counts.py`, repair with `--fix`), syntax of
  all `.puml` files, site build. Numbers inside `count:` comment markers are checked; do not edit
  them by hand

**Advisory (the job name says "advisory"; errors are ignored):**
- **Dependency Audit (cargo-vet, advisory)** — dependency audit trail (DO-178C traceability). Note
  the exemptions in `supply-chain/config.toml` pin exact versions, so every dependency bump needs a
  new entry or this job goes red.
- **Careful UB Testing (cargo-careful, advisory)**, **Unsafe Usage Report (cargo-geiger, advisory)**
- **Kani Model Checking (advisory)**, **Mutation Testing (advisory, on-demand)** — weekly or by hand;
  both end with `|| true`, so read their reports
- **Benchmark Regression Check (advisory)**, **Dependency Analysis (advisory)** — the step that
  gives each its name ignores its errors
- **Jetson Image Build**, **Build Jetson Orin UEFI**, **Jetson Orin OVMF Smoke**, **AArch64 UEFI Tick Smoke**
- **Spec-Exec Barrier Disasm Audit**, **Spec-Exec Default-On Smoke**

> **Known gap:** GitHub's required list and the `needs` of Change Gates still differ. 17 mandatory
> jobs — including `cargo-deny`, `Cyclic Dependency Check`, `API Semver Check`, `Coverage Threshold
> (93%)` and `SPIN Model Verification` — are not required checks on `develop`, so none of them can
> stop a merge yet. The repair is one setting by the owner: make **Change Gates** a required check
> on `develop` and `main`. Every required check of today is already in its `needs`. Re-derive both
> lists with `tools/ci/check-gate-parity.sh <branch>`.

**Rules for changing `ci.yml`** (checked by `scripts/check_ci_gates.py`):
- A tool's result is never thrown away in a mandatory job. These need a `# gate-ok: <reason>`
  comment there: `|| true`, `|| :`, `|| echo`, `|| exit 0`, `set +e`, a step's
  `continue-on-error` (any value but `false`), a step's `if:` that can leave the step out, a
  step's `shell:` other than `bash`, and `defaults:` of the job.
- A mandatory job runs for every pull request. An `if:` that leaves it out there is rejected,
  and **Change Gates** fails if such a job is skipped on a pull request.
- **Change Gates** has `if: always()`, alone or with a condition that holds for pull requests
  and pushes.
- Text from outside (`github.event.*`, `github.head_ref`, `github.ref_name`, such as a pull
  request title) never stands inside a `run:` script or the `script:` of
  `actions/github-script`. Hand it over through `env:`.
- A script that judges a log or a report has tests with input it must reject, and its job runs
  them before it uses the script.

**Required secrets:** `CODECOV_TOKEN`, `SONAR_TOKEN`

## Container Environment Variables

The container binary (`smallaios-container`) reads runtime configuration
from environment variables:

| Variable | Values | Purpose |
|----------|--------|---------|
| `SMALLAIOS_MODEL_DIR` | path | Directory of ONNX models to load at boot |
| `SMALLAIOS_PORT` | port | HTTP listen port (default `8080`) |
| `SMALLAIOS_GPU_BACKEND` | `cpu`, `cuda`, ... | Inference backend |
| `SMALLAIOS_MAX_MODEL_MB` | megabytes | Memory budget for model weights at load, cumulative across models (default: 80% of available memory; `0` = default) |
| `SMALLAIOS_BUS_BACKEND` | `none`, `zenoh`, `dds`, `can` | Optional bus-backed dataflow runner |
| `SMALLAIOS_CAN_DEVICE` | `loopback`, `mcp2515:<path>`, `axi:<addr>` | CAN controller for `bus_backend=can` |
| `SMALLAIOS_CAN_ROUTING` | path | TOML routing table for CAN inference. **Not read yet:** the container prints "routing file is not read yet, no CAN message reaches a model" |

See `docs/can-inference.md` for the CAN bus inference bridge and
`examples/can-routes.toml` for a routing table example. With
`SMALLAIOS_BUS_BACKEND=can` the container uses a stand-in controller and an
empty routing table, so no CAN message reaches a model.

## Crate Feature Flags

- `kernel`: `orin-gpu` (the GPU requests of the Orin power controller client; turned on by `arch/nvidia/tegra234`), `orin-rates` (off by default: the questions, the power sensor reader, the limits table and the few rate requests of `orin-llm-speed-v1`), `rates-stand-in` (QEMU test builds only: a made-up sensor and memory client; never in a board kernel), `verbose-boot`, `no-global-alloc`, `large-memory` (64 GiB page tracking; default 1 GiB), `verified-boot` (functions for boot integrity checks + measurement log; no kernel calls them)
- `security`: `pqc-hybrid` (default), `pqc-only`, `classical-only`, `formal-gate`, `verified-boot` (boot signature verification APIs)
- `onnx-rt`: `cpu` (default), `cuda`, `formal-gate`, `verified-boot` (choice of a model signature policy; no build can check a signature, so a model that carries one is refused unless the policy is `Disabled`), `gpu-profile` (per-op timing + memcpy byte counters for the hybrid GPU executor; dumps a summary to stderr at `CudaRuntime::drop`; off by default — production builds pay zero overhead); `decoder` (safetensors models and the CPU Granite session from bytes in memory, `no_std`), `safetensors` (the same from HuggingFace model directories; with `cuda` the GPU-resident Gemma session, without it the CPU decoder session for IBM Granite — `model_loader::CpuDecoderSession`). The `llm` module (tokenizer, prompt templates, sampling, generation loop, ONNX decoder adapter) is always built and `no_std`
- `net`: `ipv4`, `ipv6` (both default), `http2` (off; enables the HTTP/2 + gRPC subset used by `audit-export`), `netif` (off; interface layer over one `NetworkDevice`: ARP, ping, IPv6 link-local, DHCP, default-drop filter, TCP segment hand-off)
- `container`: `nvidia_gpu`, `formal-gate`, `bus-zenoh`, `bus-dds` (pub/sub dataflow runner placeholders — see `docs/inference-bus.md`); `safetensors` (serve Granite safetensors directories on CPU through the chat endpoints; add `cuda` for the GPU session)
- `ipc`: `formal-gate`, `onnx` (opt-in ONNX runtime integration for the dataflow runner)
- `audit-export`: `bearer` (default v1 auth), `mtls` (v2 stub — refused by config validator), `formal-gate`. Compile-time opt-in to immudb verifiable-audit-log export (`verifiable-audit-log-v1`); when off, zero code is linked.
- `tls-client`: `std` (std-IO adapter `TcpTlsStream`; activated transitively by `container`'s `audit-export` feature), `mtls` (v2 stub), `formal-gate`, `test-harness` (mock TLS 1.3 server for downstream full-handshake tests — dev-dependencies only, never production). Core stays `#![no_std]` with no features.
- `arch/aarch64`: `qemu-virt` (default), `tegra-x1`, `tegra234`, `uefi` (UEFI entry path, implied by `tegra234`), `uefi-virt-test` (the Tegra234 UEFI path on QEMU `virt`, test builds only), `contained` (with `tegra234`: for running under something more trusted; leaves out all fan, power controller and power-off code, accepts no work until a temperature is supplied, and refuses to leave UEFI at EL2), `boot-screen` (our logo, version and machine on an attached screen, drawn through UEFI before leaving it, then status, uptime, temperature and fan written into display memory; on in the normal Orin image, refused together with `contained`), `fs-block-virtio` (virtio-blk MMIO block device), `model-files` (UEFI builds: read a model from the directory `model` beside the kernel before leaving UEFI, and check it against its `SHA256SUMS`; made by `scripts/make-model-dir.py`), `llm` (then answer one prompt with it after boot, on the CPU, with the answer on serial; tested by `scripts/test-llm.sh`), `orin-gpu` (UEFI builds, off by default, refused together with `contained`: first look at the Orin GPU, only as far as `\gpu\step.txt` on the stick permits; built by `just build-kernel-uefi-gpu`, tested by `scripts/test-orin-gpu.sh`), `orin-rates` (with `orin-gpu`, off by default: the stages that `\gpu\stage.txt` names; a board kernel holds `t0` and `t1`, which read and change no rate; built by `just build-kernel-uefi-rates-llm`), `rates-test` (QEMU test builds only, cannot be combined with `tegra234`: stages T2 to T5 against stand-ins, tested by `scripts/test-orin-rates.sh`), `irq-selftest` (test builds only: the interrupt entry overwrites the registers it is about to restore and boot ends in a deliberate fault — used by the `aarch64-qemu-smoke` CI job)
- `arch/nvidia`: `tegra234` (the Orin GPU without an operating system: first steps, permitted registers, simulator tests; no CUDA), `orin-rates` (with `tegra234`: step 2 also reads which GPU units are in force; turns on the kernel's `orin-rates`), `cc_53` through `cc_100` (CUDA compute capabilities)
- `peripheral`: `i2c`, `spi`, `gpio`, `uart`, `camera-csi`, `audio-i2s`. Bundles: `sensor-io`, `vision`, `audio`, `full-peripheral`. All default OFF.
