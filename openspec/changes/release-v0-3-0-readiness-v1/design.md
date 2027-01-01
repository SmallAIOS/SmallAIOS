# Design

## Context

State of 2026-12-30: `origin/develop` is `209e784` (#289), 347 commits ahead of `main` (v0.2.1). This plan's branch joins the five finished local branches: OpenSpec layout, post-quantum plan, host comparison plan, CodeQL repairs and current documentation. Line numbers below are from this branch.

Each row marked **checked** was read in the code, or in a CI log, for this plan. The others come from the audits of 2026-12-30 and are marked **audit**. Nothing was built or run on a board for this plan.

CI evidence: run `52892349570` on `develop` (2026-12-31, all green), and run `52178812507` for the API check.

## Goals / Non-Goals

**Goals:**
- Short list before v0.3.0: what misleads or is unsafe, CI jobs that cannot fail, release mechanics.
- Every other known gap has one treatment and one home.

**Non-Goals:**
- Cryptography: `security-honest-refusal-v1` (unfinished code refuses, claims), `pqc-fips-conformance-v1` (ML-KEM and ML-DSA repair) and `pqc-cnsa2-migration-v1` (the rest). They are on the branch `change/pqc-foundation`, which split the older plan that this branch still carries.
- Making libraries without hardware access work.
- A date. v0.3.0 comes after Granite has passed on the Orin's GPU (task 9.3 of `orin-ga10b-compute-v1`).

## The gap table

Treatments:
- **FIX**: repaired before v0.3.0
- **SAY**: stated plainly as not working before v0.3.0, and refused where a user could reach it
- **LATER**: own change, named
- **DROP**: the promise is removed

### A. CI jobs that are green without a reason

| # | Promised where | What happens (evidence) | Danger if it stays | Treatment |
|---|---|---|---|---|
| A1 | "Coverage Threshold (93%)", `ci.yml:1705-1709` | The tool is piped into `tee`. Steps without `shell: bash` run as `bash -e` without `pipefail`, so only `tee` counts. Coverage is 94.06 % today, but a drop would stay green. **Checked** | Coverage can fall unseen | **FIX** 1.2 |
| A2 | "API Semver Check", `ci.yml:1597-1610` | Same pipe. In the run above the tool stopped with error E0063 and the job was green. The step that judges the result never starts. **Checked in the log** | Breaking changes pass as harmless | **FIX** 1.3, needs B1 merged first |
| A3 | "RISC-V QEMU Smoke Test", required, `ci.yml:412-423` | The log says `timeout: failed to execute process: No such file or directory`: the runner's `qemu-system-misc` no longer brings the RISC-V emulator. `\|\| true` hides it, and nothing looks at the log. With an emulator, `-nographic` and `-serial stdio` would collide. **Checked in the log** | A required check that checks nothing | **FIX** 1.4 |
| A4 | "SPIN Model Verification", `ci.yml:1350-1418` | The verifier ends with 0 even when it finds errors, and the script counts only the exit code. Three models have `errors: 1` but are printed as "OK": `InferencePipeline` (assertion), `quic_handshake` and `scheduler_fairness` (endless cycle). `PubSubRouting` stops at its 1 GB limit, also "OK". `lockout` does not work at all. Two of seven pass. The job may also fail without effect. **Checked in the log** | Failed proofs are shown as proofs | **FIX** 1.5 for the job; **LATER** `spin-models-repair-v1` for the models |
| A5 | "TLA+ Formal Verification", required, `ci.yml:838` | `continue-on-error: true`; time limits count as passed. All 23 models pass today without a time limit (24 since #295 added `BpmpChannel`). **Checked** | The first real failure will not be seen | **FIX** 1.6 |
| A6 | `just tla-verify`, `Justfile:379` | 15 models; CI has 23. **Checked** | Local "all verified" is not true | **FIX** 1.6, one list |
| A7 | "Image Size Check", required, `ci.yml:819` | `if [ -f "$bin" ]`: a missing file is skipped. The Jetson kernel is built and never measured. **Checked** | Low: builds fail earlier | **FIX** 1.7: a missing file fails. **LATER** measuring the Jetson and Orin kernels, branch `fix/ci-small-checks` |
| A8 | "Spec-Exec Default-On Smoke", `ci.yml:1300-1311` | The step prints a message if it finds a line and otherwise nothing. The outcome is the same. **Checked** | Says that a protection is on by default without checking | **LATER** `fix/ci-small-checks`: the job already says "advisory" |
| A9 | Kani and mutation jobs, `ci.yml:1340-1342`, `1438-1441` | `\| tee … \|\| true`. Run on schedule or by hand only. **Checked** | Weekly proofs may have failed for months | **FIX** 1.7: only the word "advisory" in the names. **LATER** `fix/ci-small-checks`: a real result |
| A10 | "Change Gates", `ci.yml:1718-1725`; `CLAUDE.md` "Known gap" and `tools/ci/check-gate-parity.sh` advise making it required | It has plain `needs`. If a mandatory job fails, this job is *skipped*, and GitHub accepts a skipped required check. The advice would therefore not help. **Checked; the GitHub rule is from its documentation, to be proven in task 1.8** | A gate that opens when something breaks | **FIX** 1.8, then the owner makes it required |
| A11 | `CLAUDE.md` "Known gap" | Nine mandatory jobs, `cargo-deny` and coverage among them, are not required on `develop`. `main` requires "Semver PR Title Check", `develop` does not. **Checked through the GitHub API** | A merge with a known vulnerability is possible | **FIX** 1.9 and 1.10 |
| A12 | "Unit Tests (arch-apple)" | Cancelled in 5 of 14 recent runs, each after about 15 minutes with no machine assigned. Our code never started. **Checked** | Would block merges by chance once A10 is done | **FIX** 1.8: own job, not mandatory; needed for a release |
| A13 | Pre-commit hook: "WARNING: Known vulnerabilities in dependencies" | **False alarm.** `cargo-audit` 0.21.2 cannot read entries with CVSS 4.0 and stops before it looks at anything. The hook reports every error as a vulnerability. `cargo deny check advisories` finds none; GitHub lists none. `serde` 1.0.229 is withdrawn by its authors ("yanked"). **Checked** | People learn to ignore the warning | **FIX** 1.7 (the message), 3.1 |
| A14 | "Miri UB Detection (kernel)", weekly | Cancelled at the two-hour limit in a run started by hand on `change/orin-boot-screen` on 2026-12-28 (`52345267008`). The weekly run of that day on `develop`, without that code, passed for `kernel` in 25 minutes and was red because its macOS job was cancelled (`52322326795`). No weekly run since #295. **Checked** | A red run hides the next real error | **LATER**, normal fix branch `fix/miri-kernel-time` |
| A15 | `formal-verification` spec, Lean proofs | No CI job, and `CapabilityNonForgery.lean:144` contains `sorry`. **Checked** | A proof with a hole is called a proof | **SAY** in the notes; **LATER** `formal-proving-and-redteam-v1`, phase 1 |
| A16 | `coverage-ci-gates` spec, patch coverage | `codecov.yml:21` has `informational: true`. **Checked** | Low | **LATER** `spec-truth-cleanup-v1` |
| A17 | "API Semver Check", `ci.yml:1614` | The title of the pull request is pasted into the shell script, so its text can run as a command. The step does not start today; repairing A2 starts it. The title check at `ci.yml:1188` does it safely. **Checked** | A stranger could run commands in the job. Limited: its token can only read | **FIX** 1.3, in the same commit as A2 |

### B. Behaviour that misleads a user

| # | Promised where | What the code does (evidence) | Danger if it stays | Treatment |
|---|---|---|---|---|
| B1 | `CLAUDE.md` (`safetensors` with `cuda`), `container` feature list | Does not compile: `Session` in `onnx-rt/src/session.rs:1250-1262` lacks `input_shapes`. CI never builds the pair. Also open on the Orin branches. **Checked** | A documented build is broken, and A2 stays blind | **FIX** 1.1 |
| B2 | `GET /metrics`, `container/src/handlers.rs:399-411` | Always `models_loaded 0` and `inference_requests_total 0`. **Checked** | An operator sees a healthy, idle server that is neither | **FIX** 2.1 |
| B3 | `docker-compose.yml:28` | Asks `/health` with `curl`; the server has `/healthz`, and the image (`FROM scratch`) has no shell. Never healthy. The binary's own `--health-check` does not help: it prints "ok" and ends without asking any server (`container/src/main.rs:58-61`), and the runbook uses it as the proof of a good release. **Checked** | First contact looks broken, and a dead server passes the release check | **FIX** 2.2 |
| B4 | `scripts/qemu-boot-inference-test.sh:58-60`, `scripts/qemu-net-test.sh:43`, six more in comments and hints | Call `make`; there is no Makefile. **Checked** | Scripts stop at once | **FIX** 2.3 for the two that call it; **LATER** the hints, `fix/ci-small-checks` |
| B5 | `arch/nvidia/firmware/LICENSE-NVIDIA` | A permissive text without a source, in a folder that holds no firmware. It says that anyone may distribute NVIDIA's firmware. It differs from the licence text of L4T r36.4. **Checked** | A user could rely on a right that does not exist. It is in every source archive | **FIX** 2.4 |
| B6 | Release file `smallaios-x86_64`, `just run-x86` | `_start` (`arch/x86_64/src/boot.rs:46-80`) expects 64-bit mode; a Multiboot2 loader enters in 32-bit mode; the file has no header for `qemu -kernel`. No boot is recorded. If it ran, it would print and halt. **Code checked, not run** | We shipped a kernel twice that probably never started | **SAY** and **DROP** the file from the release (5.2); **LATER** `x86-64-boot-repair-v1` |
| B7 | README: container | Plain HTTP on `0.0.0.0` (`container/src/main.rs:165`), no login. Stated in the README on this branch. **Checked** | Prompts and models are open to the network | **SAY** (done), repeat in the notes; **LATER** `container-access-control-v1` |
| B8 | `ipc`/`usb` API: xHCI | `usb/src/xhci/controller.rs:258-280` reports a finished transfer without moving data. No program uses it. **Checked** | Low today; false success for a later caller | **SAY**; **LATER** `driver-truth-and-wiring-v1`, first task: return "unsupported" |
| B9 | Compliance tables in `security/src/compliance` | `crypto_boundary.rs:66-74` calls AES-256-GCM a stub although it works; `nist_controls.rs` marks many controls "implemented" that nothing enforces. **Checked in part** | A reader takes the table as evidence | **SAY**: `security-honest-refusal-v1` 3.1, which corrects `security/src/compliance`, **before** |
| B10 | `docs/jetson-quickstart.md:142` | Advises `nvpmodel -m 0` and `jetson_clocks` for any Orin. After a "Super" flash, mode 0 on an Orin NX is MAXN_SUPER, and Seeed warns that this can damage a J4012 on its J401 carrier. **Line checked; the warning is from the research for `llm-host-comparison-v1`** | A user of our release may damage the board | **FIX** 2.6 |
| B11 | `SMALLAIOS_CAN_ROUTING`, `container/src/main.rs:688,745` | The path is printed as if it were used, but the routing table is always empty. Real CAN controllers are replaced by a mock, with a warning. **Checked** | No CAN message ever reaches a model, and the log looks fine | **SAY**: the log and the notes, 2.7. Reading the file: **LATER** `driver-truth-and-wiring-v1` |
| B12 | Granite in the container | Works only with feature `safetensors`, which no Dockerfile turns on. **Checked** | A release about Granite whose container cannot serve it | **SAY** in the notes; the README on this branch already does |
| B13 | Debug output | Types with chat prompts and answers print them in full. No place in the running system does so today. **Audit** | Private text in a later log line | **LATER** `container-access-control-v1` |

### C. Security: owned by three other changes

Short names: **R** = `security-honest-refusal-v1`, **F** = `pqc-fips-conformance-v1`, **P** = `pqc-cnsa2-migration-v1`. Not repeated here. "Before" means that the task there must be done before v0.3.0.

| # | Gap | What the code does (evidence) | Danger if it stays | Treatment |
|---|---|---|---|---|
| C1 | Model signatures | `onnx-rt/src/model_verify.rs:84-96` returns `Verified` for any file with the marker. Only with feature `verified-boot`, which no product build uses. **Checked** | False "verified" | **FIX** R 2.2 and 2.3, **before** |
| C2 | Random generator | `csprng.rs:173-177` uses zeros when RDRAND fails and reports success. **Checked** | Predictable keys | **FIX** R 2.1, **before**. Done in commit `f5378a8` on `change/pqc-foundation`, not merged |
| C3 | IPC TLS | `ipc/src/tls.rs:231-239` sends zeros as proof and marks any peer verified. No caller. **Checked** | False authentication | Refuses: R 2.4, **before** |
| C4 | QUIC and HTTP/3 | `net/src/quic/protection.rs:116-150` XORs with one key byte; key schedule likewise. Fixed "random" bytes. No program uses it. **Checked** | Looks encrypted, is not | Refuses: R 2.6, **before**; **LATER** `quic-real-crypto-v1` |
| C5 | QUIC connection IDs | Start value is the constant `0x5A11_A105` (`connid.rs:101`), so reset tokens can be predicted. **Checked** | None while QUIC refuses | **LATER** `quic-real-crypto-v1` |
| C6 | Boot integrity | `measure_kernel` is called only by tests; no `arch` crate enables `verified-boot`; `docs/boot-security-matrix.md:76-77,85` says "SmallAIOS-verified". **Checked** | A reader trusts a missing protection | **SAY**: claims R 3.1, **before**; protection **LATER**, P 4.8, and `boot-root-of-trust-v1` |
| C7 | ML-KEM-768, ML-DSA-65 | Wrong results for all official vectors. ML-KEM is reached only with `require_pqc = true`, and then the connection to a standard server fails. **Audit** | "Post-quantum" is not true | **SAY**: R 3.1, **before**; repair: F |
| C8 | `CLAUDE.md`: "every primitive replays an official vector corpus" | Not true for ML-KEM, ML-DSA, SHAKE256 and RSA-PSS. **Audit** | False claim | **SAY**: R 3.1, **before**; vectors: F |
| C9 | AES "table-less" | `aes_gcm.rs:237-250,288` indexes a table with secret bytes. **Checked** | Timing leak on shared machines | **SAY** in the notes; repair: P 6.8 |
| C10 | RSA of 3072 bits | `rsa_pss.rs:35` accepts 2048. **Checked** | Weaker than specified; affects audit export | **SAY** in the notes; repair: P 5.3 |
| C11 | Overlay signatures | Code is stricter than the spec. **Audit** | None | P, spec already changed |
| C12 | DDS security | `bus/src/dds/security.rs:206-275`: any token that is not empty counts as "Authenticated", and every publish and subscribe is allowed. No caller outside its tests. **Checked** | False authentication | Refuses: R 2.5, **before** |
| C13 | Signed policy files | `security/src/policy.rs:174-176`: the signature is read and ignored. `load_external_policy` in the container's boot code uses it, but only tests call that today. **Checked** | None today; a later caller would accept any policy | Refuses: R 2.8, **before** |
| C14 | Signed audit checkpoints | On by default (`mgmt/src/config.rs:207`), but `NoopSigner` returns an empty signature as success. **Checked** | An unsigned log is taken for a signed one | Refuses: R 2.7, **before** |
| C15 | Random numbers in the bare-metal kernels | `seed_csprng` (`kernel/src/state.rs:233`) has no caller, so the generator refuses. **Checked** | None: it refuses | **SAY** in the notes; P 6.2 |

### D. Libraries without a connection

The README on this branch calls all of these "library only", so nothing more is needed before v0.3.0 than the same words in the notes.

| # | Promised where | What the code does (evidence) | Danger if it stays | Treatment |
|---|---|---|---|---|
| D1 | `auth-roles` spec | `current_role()` always returns `None` (`kernel/src/syscall/mod.rs:442-456`); the gate is off, and only a test turns it on. **Checked** | None today: no kernel runs tasks. Serious later | **SAY**; **LATER** `kernel-role-enforcement-v1` |
| D2 | Eleven peripheral drivers | `read_reg` always returns `MmioError`, for example `uart/pl011.rs:88`. **Checked** | None: they refuse | **SAY**; **LATER** `peripheral-mmio-v1` |
| D3 | squashfs with zstd | Usual images are refused with `Unsupported` (`zstd.rs:78,216`). **Checked** | None: it refuses | **SAY**; **LATER** `squashfs-zstd-full-v1` |
| D4 | USB gadget, HackRF, Pluto, RTL8169, virtio-net, DHCP, GICv2 | No caller, or no hardware access. **Audit; callers of RTL8169 and DHCP checked** | A reader expects support | **SAY**; **LATER** `driver-truth-and-wiring-v1`: per driver, connect it or drop its spec |
| D5 | `IqRingBuffer::write`, `sdr/src/pipeline.rs:61-83` | The read position is not renewed in the loop, so after a large overflow the buffer looks empty. **Checked** | Loses samples in a library nobody runs | **LATER**, same change as D4 |
| D6 | Claims in the main specs | Dozens of smaller differences, listed in the results of `openspec-layout-cleanup-v1`; also `make` commands, and `docs-site`/`docs-ci-deploy`, which demand a public PlantUML server. `openspec validate --all` fails for four older changes: `network-management-v1`, `remote-update-v1`, `orin-baremetal-llm-cpu-v1`, `orin-ga10b-compute-v1` | Specs cannot be used as the truth | **LATER** `spec-truth-cleanup-v1`: per requirement, keep as goal with a change, or remove; also the first two failing changes. The two Orin changes get their specs with merge groups 3 and 4 |

### E. Release mechanics

| # | Promised where | What happens (evidence) | Danger if it stays | Treatment |
|---|---|---|---|---|
| E1 | Release notes, `release.yml` "Extract changelog" | v0.2.0 and v0.2.1 were published with "Release v0.2.x" as the only text. `just changelog` runs before the tag exists, so its section is called "Unreleased". `develop` is squashed into `main`, so on `main` the tool sees one commit, which it skips. `CHANGELOG.md` has 12 lines and no v0.2.1. **Checked** | Nobody learns what changed or what is not protected | **FIX** 4.1, 4.4 |
| E2 | `scripts/suggest-release-bump.sh` in runbook step 4 | On `main` it would see only "chore: release …" and suggest "none"; on `develop` it says "minor". **Checked** | Wrong version | **FIX** 4.5 |
| E3 | Release files, `release.yml:84` | A missing kernel is skipped without an error. **Checked** | Incomplete release | **FIX** 4.2 |
| E4 | Order in `release.yml` | The tag publishes at once (`draft: false`), and the container job does not wait for the kernels: `latest` can move although the release failed. **Checked** | A bad release is public before anyone looked | **FIX** 4.2, 4.3 |
| E5 | Runbook | `origin/develop:docs/release-runbook.md:57,60` still says `make`. Corrected on this branch, but steps 2 to 5 rest on E1, E2 and E4. **Checked** | Release day stalls | **FIX** 4.5 |
| E6 | Documentation site | The `github-pages` environment allows only `develop`; the site is deployed only from `main`. The deployment will be refused. **Checked through the GitHub API** | Documentation of the release does not appear | **FIX** 4.6, owner |
| E7 | Orin image | No release job builds it. **Checked** | The main feature of v0.3.0 is not in the release | **FIX** package 5 |
| E8 | Signatures | None. **Checked** | Downloads cannot be tied to us | **SAY**: checksums only; signatures: P 4.11 |
| E9 | Pinned CI actions | By tag, not by commit | A changed action could alter a release | **LATER**, P 4.11 |

### State of each row, 2026-12-31

Read on the branch `release/0.3.0`, which holds `develop` up to #308 and the head of #309. "CI" is run `53063140643` on `develop` (`10f6a0d`). **Open** rows keep task 7.1 open. "Roadmap" is the section "Gaps known at v0.3.0 without a plan of their own" of `docs/advanced-features-roadmap.md`. "Notes" is `docs/releases/v0.3.0.md`.

| Row | Treatment | State |
|---|---|---|
| A1, A2, A17 | FIX | Done: #305 (1.2, 1.3) |
| A3 | FIX | Done: #305; the CI job shows the boot log and passes (1.4) |
| A4 | FIX, LATER | Done: #305; the CI job names 2 verified and 5 known failing models (1.5). Models: roadmap |
| A5, A6 | FIX | Done: #305 (1.6) |
| A7, A9 | FIX, LATER | Done: #305 (1.7). Rest: roadmap |
| A8 | LATER | Roadmap |
| A10, A12 | FIX | **Open**: the jobs are rewritten (#305); the trial pull request with a failing job and a run with a cancelled macOS job are missing (1.8) |
| A11 | FIX | **Open**: the script and the advice are done (1.9); `Change Gates` is a required check on neither branch (1.10, owner) |
| A13 | FIX | Done: #305 (1.7) and #304 (3.1) |
| A14, A16 | LATER | Roadmap |
| A15 | SAY, LATER | Notes and README; `formal-proving-and-redteam-v1` |
| B1 | FIX | Done: #302 (1.1) |
| B2, B3, B5, B10 | FIX | Done: #306 (2.1, 2.2, 2.4, 2.6) |
| B4 | FIX, LATER | Done: #306 (2.3). Hints: roadmap |
| B6 | SAY, DROP, LATER | Notes and README; not in `ci/release-files.toml`; roadmap. **Open**: a rehearsal that no longer lists the file (5.2) |
| B7, B8, B12 | SAY, LATER | Notes and README. B7, B8: roadmap |
| B9 | SAY | Notes and README; the tables are corrected in #309. **Open** until #309 is merged (2.5) |
| B11 | SAY, LATER | Log line in #306 (2.7), notes; roadmap |
| B13 | LATER | Roadmap |
| C1, C2, C3, C4, C12, C13, C14 | FIX | Each refuses and has a refusal test on this branch. **Open** until #309 is merged (2.5, 6.6) |
| C5 | LATER | Roadmap; QUIC refuses |
| C6 | SAY, LATER | Notes; "SmallAIOS-verified" is gone from `docs/boot-security-matrix.md`; P 4.8 and `boot-root-of-trust-v1`. **Open** until #309 is merged (2.5) |
| C7, C8 | SAY | Repaired in #309, so the notes name what remains. **Open** until #309 is merged (2.5) |
| C9, C10, C15 | SAY | Notes and README; P 6.8, 5.3, 6.2 |
| C11 | P | The spec is changed; nothing to do here |
| D1, D2, D3, D4 | SAY, LATER | Notes and the README's words "library only"; roadmap |
| D5, D6 | LATER | Roadmap |
| E1 | FIX | Done: notes (4.1) and changelog (4.4, 7.2) are on this branch |
| E2, E5 | FIX | **Open**: the runbook is rewritten (#307); steps 4, 7, 8 and 10 are not walked yet (4.5) |
| E3, E4 | FIX | **Open**: written (#307); a rehearsal on GitHub is missing (4.2, 4.3) |
| E6 | FIX | **Open**: the `github-pages` environment still allows only `develop` (4.6, owner) |
| E7 | FIX | **Open**: archive and guide are done (#308; 5.1, 5.3); the trial with a rehearsal archive and the boot by the owner are missing (5.4, 5.6) |
| E8 | SAY | Notes and README; P 4.11 |
| E9 | LATER | P 4.11 |

Found while the notes were checked, not in the table above: the Go program in `kubelet/` reports made-up health, status and resources, and the kernel feature `fs-block-virtio` does not build. Both are in the notes; no change is planned for them yet.

## Decisions

### 1. The must-list
**FIX** before v0.3.0: A1 to A7, A9 to A13, A17, B1 to B5, B10, E1 to E7. In `security-honest-refusal-v1`: C1 to C4 and C12 to C14, and the claims B9, C6 to C8. A7, A9, A13 and B4 are cut down to the few lines that stop them from misleading. **SAY**: the rest, mostly by the README on this branch and by the notes. Rejected: repairing the SPIN models, x86-64 boot or ML-KEM first. They need open-ended work and mislead nobody once they are named.

### 2. Shell steps stop in pipes
`defaults: run: shell: bash` at the top of `ci.yml` and `release.yml`; GitHub then runs `bash --noprofile --norc -eo pipefail`. This covers new steps too. Rejected: `set -o pipefail` in each step, which is how A1 and A2 were forgotten. Risk: `grep -q` behind a pipe can end the first program early; those lines (`ci.yml:1309`, `fs-interop.yml:65`) read from a file instead.

**API check.** The step must tell "breaking change found" from "tool failed", by the summary line of each crate and not by the exit code alone. Today any failure passes if the title contains a `!`. The tool also builds the base branch, so B1 must be merged before the check can become strict. Pull requests to `develop` with a breaking change need `!` in the title, which will apply to merge group 4 as well. For the release, the tool should accept breaking changes, because 0.2 to 0.3 allows them under Cargo's rules; the rehearsal shows whether it does, and whether v0.2.1 can be built as base.

### 3. A small check of the workflow files
`scripts/check_ci_gates.py`, run in the required `Format Check`, rejects in mandatory jobs: `continue-on-error: true` on the job, `|| true` behind a tool without a later judgement (allowed lines carry a comment with the reason), jobs that are neither mandatory nor named "advisory", and in all jobs text from outside (`github.event.*`, `github.head_ref`) inside `run`; such text goes through `env`. It has good and bad examples as tests. This keeps the rules without anyone remembering them.

Added while doing 1.8 and 1.9, and after a review on 2026-12-31:
- A third class, `# not-gated: <job> -- <reason>`, for jobs that are neither mandatory nor advisory: the macOS tests of decision 4, fuzzing, Miri and the GPU container build.
- Other spellings of the same faults count too: any `continue-on-error` but `false`; `|| :`, `|| echo`, `|| exit 0`; `set +e`; a step `if:` that can leave the step out; a step `shell:` other than `bash`; `defaults:` of a job. Text from outside is also looked for in the `script:` of `actions/github-script`, and `github.ref_name` counts as such text.
- A mandatory job must run for every pull request, and the `if:` of `Change Gates` must hold for pull requests and pushes. Without these two rules the check passed a gate that checked nothing: decision 4 accepts a skipped job that the event does not have, so a job with `if: github.event_name == 'schedule'` was never judged.

### 4. The summary job
`Change Gates` gets `if: always()` and reads the results of all `needs`. Everything except `success` fails, apart from jobs that the event does not have. On a pull request no job is excused this way: every mandatory job must run there. The job runs for pushes too. The six required checks missing from its list are added. Afterwards the required list on both branches needs only `Change Gates` and the checks that come from other services (SonarCloud reports through its own job). The old entries stay until the summary has failed once on purpose.

### 5. SPIN: tell the truth, then repair
The script judges the output: `errors: 0` and no "Search not completed" is a pass. Known faults are in `formal/known-failures.toml` with reason and change name. The job then becomes mandatory. Starting content: `InferencePipeline`, `quic_handshake`, `scheduler_fairness`, `PubSubRouting`, `lockout`. `scheduler_fairness` deserves the first look: its cycle may be a real way to starve a task.

### 6. How the branches reach `develop`

| Group | Content | How |
|---|---|---|
| 1 | #289 (merged), #290, #291 | now |
| 2 | #295, which carries #292, #293 and #294 | now, one pull request |
| 3 | #296, Granite on the CPU | after 2 |
| 4 | #297 to #301, the GPU | after the board run in which every product is compared. **One pull request:** retarget #301 to `develop`, as was done with #295; close the others with a link |
| 5 | This branch, with all five local branches in it | **one pull request**, after 3 |
| 6 | `change/pqc-foundation`: `security-honest-refusal-v1` | after 5, before the release, its own pull request. If ML-KEM and ML-DSA work follows on the same branch, only what is finished goes in |

Squash merges break stacks: `develop` then has the content of the lower branch under another commit, and files added there conflict. A trial merge of #301's local branch into this one conflicts in 11 files today: `ci.yml`, `CLAUDE.md`, four sources and the manifest of `arch/aarch64`, `kernel/src/fdt.rs`, the roadmap, the board guide and the tasks of `unikernel-orin-bringup-v1`. Merging groups 2 and 3 first will solve a part of them. `change/pqc-foundation` merges without conflict. Procedure for each next branch: merge `origin/develop` into it, take the upper branch's side where the lower one is contained in it, then compare: `git diff origin/develop...` must show only the branch's own work.

Much of this work exists only on one PC: 14 commits of the GPU branch and all branches of groups 5 and 6. Task 6.1 pushes them first, as a backup.

Group 5 does not depend on group 4. If the board run is late, it goes first. The conflict between the CodeQL and documentation branches in `net/src/quic/tls.rs` is solved here: warnings kept, and the `Debug` that hides secrets kept.

Dependency updates #266, #269, #287 and #288 go between the groups. #287 replaces the withdrawn `serde`. #266 fails `cargo-deny` on an old base (RUSTSEC-2026-0385 in `ctutils`) and needs a rebase first. #286 (operator contract, breaking) waits until after v0.3.0.

### 7. `develop` to `main` with a merge commit
Not squashed any more. `main` then knows every commit: changelog and version tools work, and the merge back changes no file. The merge back is still needed: `main` accepts only branches that contain its newest commit, so without it the next release is blocked. It must be a merge commit too. GitHub allows merge commits in this repository. Rejected: keep squashing and special-case the tools.

### 8. Notes and changelog are made on `develop`
`docs/releases/v0.3.0.md` is written by hand and is the text of the release. `CHANGELOG.md` is generated before the release pull request with an explicit tag name, reduced once by hand to what came after v0.2.1. The version bump goes to `develop` in the same preparing pull request, before the rehearsal. The release pull request then changes nothing by itself. After the rehearsal nothing else is merged into `develop` until the tag is set; otherwise the rehearsal is repeated. The tag is then set on the merge commit. `release.toml` loses the changelog hook and the `main`-only rule.

### 9. Draft first
On a tag, `release.yml` builds everything, compares with `ci/release-files.toml`, makes checksums and creates a **draft**. The container is pushed only when the draft is published (`release: published`). `workflow_dispatch` does the same without a draft: the rehearsal.

### 10. What v0.3.0 contains

| File | Shipped | Note |
|---|---|---|
| Container image, x86-64 and ARM64, CPU | yes | on ghcr.io. ONNX models only; Granite needs an own build with `safetensors` (B12) |
| `smallaios-aarch64` | yes | boots in QEMU in CI |
| `smallaios-riscv64` | yes | once A3 is fixed; boots, prints, halts |
| `smallaios-x86_64` | **no** | B6 |
| `smallaios-orin-nx-v0.3.0.zip` | yes | see decision 11 |
| `SHA256SUMS` | yes | unsigned |
| GPU container images | no | they contain NVIDIA's base image; the Dockerfiles are in the source |

### 11. The Orin archive
Contents: `EFI/BOOT/BOOTAA64.EFI` from `just build-kernel-uefi-gpu-llm`, a one-page `README.txt` with the safety rules, the licences of everything inside (Apache-2.0, Inter font, MIT texts for facts from nvgpu), and links to the board guide. One kernel is enough: without `\gpu\step.txt` it never touches the GPU, and without a model it only boots. It holds NVIDIA's checksums, not NVIDIA's files.

Supported and tested: Orin NX 16 GB, firmware 36.4.7. Other Orins are "not tried".

**As built (task 5.1, 2026-12-31).** `scripts/orin_archive.py` makes and checks the archive; the CI job "Orin Archive" and `release.yml` call it, and `ci/release-files.toml` names the archive and the build of its kernel in an `[[archive]]` entry. The archive has five files and no top folder, so that the folder `EFI` can be copied straight to a stick: `EFI/BOOT/BOOTAA64.EFI`, `README.txt`, `LICENSE.txt` (Apache-2.0), `LICENSES/Inter-OFL-1.1.txt`, `LICENSES/MIT-nvgpu.txt`. The kernel links no third-party crate, and the build fails if that changes. The scripts that fetch the model, copy the firmware and build the GPU kernels are not in the archive: they come from the source at the tag, and the guide of task 5.3 must say so. The check cannot find a firmware file that is built into the kernel, because only the checksums of the firmware are known; it limits the kernel to 16 MiB and looks for the start of a compiled GPU kernel at every place of every file.

**What may be shipped** (reading of the texts, not legal advice):

| Part | Licence as read | v0.3.0 |
|---|---|---|
| Our kernel, sources, the PTX that our Rust compiler writes | Ours, Apache-2.0 | ship the kernel and sources |
| GPU kernels after `ptxas` or `nvcc` | Text: the CUDA Toolkit End User License Agreement, "Last updated: January 12, 2024", as installed with CUDA 12.6.3 (`EULA.txt`). It names no general right to pass on compiler output. Section 1.1.1 allows to "Distribute those portions of the SDK that are identified in this Agreement as distributable"; Attachment A (2.6) lists them, all libraries and headers, and neither `ptxas` nor `nvcc` is among them (the word `ptxas` is not in the text). Section 1.1.2 point 4: "Unless a developer tool is identified in this Agreement as distributable, it is delivered for your internal use only"; that speaks of the tool, not of what it writes. Output is named once, in 1.2 point 8: no reverse engineering of "the output generated using SDK elements for the purpose of translating such output artifacts to target a non-NVIDIA platform". Section 1.3 point 2: "You hold all rights, title and interest in and to your applications". That speaks for shipping, but it does not name compiler output. Section 2.1 fits our use: "to develop applications only for use in systems with NVIDIA GPUs". Our images contain only our code, but the right is **not clearly stated** | do not ship; the user runs `scripts/build_gpu_kernels.py` |
| GPU firmware | Text: the "NVIDIA Driver License Agreement (v. November 23, 2023)" in `/usr/share/doc/nvidia-l4t-firmware/copyright` of the package `nvidia-l4t-firmware` 36.4.7-20250918154033. It is the same agreement, word for word, as the Tegra licence file of L4T r36.4. The package has no other licence for the files in `ga10b`, and its header says: "If the License or Copyright for a file is not available, the file is packaged under the NVIDIA EULA License described below." Section 1.1 grants a "non-exclusive, revocable, non-transferable" licence, and 1.1(d) allows to "Distribute the SOFTWARE provided for use with operating systems distributed under the terms of an OSI-approved open source license", if "the binary files thereof are not modified in any way" and "this Agreement is provided to each SOFTWARE recipient". So shipping is **probably allowed**. But: the licence is revocable and ends by itself on a breach (section 7; "Your prior distributions according to this Agreement are not affected by termination"); 2.10 says the software "is not tested or certified by NVIDIA" for a "Critical Application", with avionics as an example; 2.11 makes the user "defend, indemnify and hold harmless NVIDIA". Not in this table before: 2.1 allows firmware "only ... in NVIDIA Platforms", which an Orin is, and names no operating system, so use under SmallAIOS is inside it as read; 2.9 forbids use "in any manner that would cause it to become subject to an open source software license", so the files would have to stay apart from our Apache-2.0 parts under their own licence; 2.2 and 2.6 forbid reverse engineering and getting around "encryption, security ... or authentication", and our driver loads the files unchanged and looks into none | do not ship; the owner decided so on 2026-12-28. The user runs `scripts/orin-gpu-firmware.sh` with an own L4T package |
| Granite 4.0 350M weights | Apache-2.0, may be passed on with its licence | do not ship: about 0.7 GB, and the original source with a checksum is better. `scripts/make-model-dir.py` fetches and checks it |
| Third-party Rust crates in the binaries | Permissive only, enforced by `cargo-deny` | ship a generated list of licences |

### 12. Board check of the released file
Two steps, because a draft is hidden but its tag and the source archive of that tag are public at once, and the commit is then already on `main`:

1. **Before the release pull request:** the archive of the rehearsal is booted, once without GPU settings and once with the full question.
2. **Before publishing:** the archive of the draft. If the checksum of its `BOOTAA64.EFI` equals the one from step 1, no second visit is needed. Otherwise the same two boots are repeated.

The checksum goes into `docs/benchmarks/granite-orin-bare-metal.md`. If step 2 fails, the draft is deleted and the repair becomes v0.3.1; the public tag is neither moved nor reused.

## Decisions for the owner

The plan assumes the recommendation in each row.

| # | Question | Recommendation |
|---|---|---|
| O1 | Groups 4 and 5 as one pull request each? | **Yes.** Less waiting and only one conflict round each |
| O2 | `develop` to `main` as a merge commit? | **Yes**, see decision 7 |
| O3 | Leave NVIDIA's firmware, compiled GPU kernels and weights out? | **Yes.** Costs the user three commands, avoids every licence question |
| O4 | Drop the x86-64 bare-metal file from the release? | **Yes**, until it has booted once |
| O5 | Make `Change Gates` a required check on both branches, macOS not? | **Yes**, after it has failed once on purpose |
| O6 | Which security tasks must be done before v0.3.0? | **Groups 2 and 3 of `security-honest-refusal-v1`** (refuse, and correct the claims). Its group 1 and the repair in `pqc-fips-conformance-v1` are not needed for an honest release |
| O7 | Let five SPIN models fail publicly with a list? | **Yes.** Repairing them first has no known end |
| O8 | #286 after v0.3.0? | **Yes.** It changes the interface that the GPU work rests on |
| O9 | May the documentation site be deployed from `main`? | **Yes**, one setting |
| O10 | If the GPU run does not pass soon: release without the GPU? | **No, wait.** It is the reason for v0.3.0. Groups 1 to 3 and 5 go to `develop` meanwhile |

## Risks / Trade-offs

- [Real errors appear when jobs can fail] → Work package 1 starts with B1. Each job is fixed in its own commit; an error found gets a fix or a public entry, never a new `|| true`.
- [`ci.yml` is also changed by the Orin branches, 333 added lines] → Work package 1 begins after merge group 3. Only the top-level default touches all jobs.
- [One big pull request for the GPU is hard to review] → Its parts were reviewed as #297 to #301; the summary links them. Only the merge is new.
- [A merge commit brings old commits into the changelog once] → The range is cut by hand for v0.3.0.
- [The refusal tasks belong to another change and could be late] → Task 2.5 checks them, merge group 6 brings them in. Without them, no tag.
- [Users run the board image without supervision] → Warning on the first line of the archive's README, the notes and the boot screen guide.
- [A failed board check after the tag leaves a public v0.3.0 tag without a release] → The rehearsal's file is booted first; what remains is a difference between two builds of the same content.
- [Licence reading is wrong] → Nothing in question is shipped, and the check of the Orin archive refuses it (task 5.1).

## Migration Plan

1. Push all local branches as a backup.
2. Merge groups 1 to 3, then 5 and 6; packages 1 to 5 of `tasks.md` in between.
3. Board run, merge group 4.
4. Version and changelog on `develop`, rehearsal, board check of its file.
5. Release pull request, tag, draft, comparison, publish, merge back.

Rollback before the tag: repair on `develop` and repeat the rehearsal. After the tag: never move or reuse it; delete the draft, or mark v0.3.0 as withdrawn if it was published, and release v0.3.1.

## Follow-up changes that should exist

Not written here; one line each.

| Change | Purpose | Gaps |
|---|---|---|
| `spin-models-repair-v1` | Repair five SPIN models, first `scheduler_fairness` | A4 |
| `x86-64-boot-repair-v1` | 32-bit entry, boot test in CI, back into the release | B6 |
| `container-access-control-v1` | Login and TLS for the HTTP service, or a tested proxy set-up; no chat text in debug output | B7, B13 |
| `quic-real-crypto-v1` | Real key schedule, encryption and random IDs, or remove QUIC | C4, C5 |
| `kernel-role-enforcement-v1` | Connect roles and system calls before any kernel runs tasks | D1 |
| `peripheral-mmio-v1` | Real register access for eleven drivers, starting with one that a board needs | D2 |
| `squashfs-zstd-full-v1` | Read ordinary zstd images; test with `mksquashfs` | D3 |
| `driver-truth-and-wiring-v1` | Per driver: connect it, or drop it and its spec | B8, B11, D4, D5 |
| `spec-truth-cleanup-v1` | Compare main specs with the code; keep or remove each claim | A16, D6 |

Two ordinary fix branches are enough for `fix/ci-small-checks` (A7, A8, A9 and the hints of B4) and `fix/miri-kernel-time` (A14).

Existing changes that take gaps: the three security changes (section C, B9, E8, E9), `formal-proving-and-redteam-v1` (A15), `boot-root-of-trust-v1` (C6). `formal-proving-and-redteam-v1` needs two corrections before it is started: its task 1.1.7 relies on the old `change-gates`, and its delta folder `13-formal-verification` matches no main spec.

## Sources

- [CUDA EULA](https://docs.nvidia.com/cuda/eula/index.html), and the copy installed with CUDA 12.6
- [Tegra licence of L4T r36.4](https://developer.download.nvidia.com/embedded/L4T/r36_Release_v4.0/release/Tegra_Software_License_Agreement-Tegra-Linux.txt)

**The texts behind the table in decision 11** (task 5.5, read on 2026-12-31). They were downloaded to a temporary folder and are not in the repository. Quotes in the table are from these files. The comparison is a reading, not legal advice.

| Text | Where from | SHA-256 |
|---|---|---|
| Package `nvidia-l4t-firmware` 36.4.7-20250918154033, 2,295,804 bytes | <https://repo.download.nvidia.com/jetson/t234/pool/main/n/nvidia-l4t-firmware/nvidia-l4t-firmware_36.4.7-20250918154033_arm64.deb>; the index <https://repo.download.nvidia.com/jetson/t234/dists/r36.4/main/binary-arm64/Packages.gz> states the same checksum | `38dc5a85b4519a6ba1ff2792ae1e00baabbf12e1b7438b9aefdce424da154acb` |
| Its licence file, 23,174 bytes | `/usr/share/doc/nvidia-l4t-firmware/copyright` inside the package | `26c3970822512de854f41c4bf8818b73a00d35eb311047ff1266ac5800014dbd` |
| Tegra licence file of L4T r36.4, 22,742 bytes | the link above | `608b4d67aa47337bc9bd50425647715db99eec08a9c02e59e3abe258681fbb5b` |
| CUDA EULA as installed with CUDA 12.6.3 (`nvcc` 12.6.85), 63,021 bytes | `/usr/local/cuda-12.6/EULA.txt` on the build PC | `e2c71babfd18a8e69542dd7e9ca018f9caa438094001a58e6bc4d8c999bf0d07` |
| CUDA EULA page of 12.6.3 | <https://docs.nvidia.com/cuda/archive/12.6.3/eula/index.html> | `676a5b14c2d308fb2ee868b12e20c266251a53a933a116a5b68a5413e9016af0` (the page as served that day) |

What was compared, by a script, after making spaces and quotation marks alike:
- The agreement in the package's licence file is contained word for word in the Tegra licence file. Both end with "(v. November 23, 2023)".
- All 11 files of `scripts/orin-gpu-firmware.list` are in `/lib/firmware/nvidia/ga10b` of this package with the listed size and SHA-256. They were hashed from the package's stream and not unpacked. The folder has 17 files.
- The six sentences quoted from the CUDA EULA are in the installed file and in the page of 12.6.3 alike, and both say "Last updated: January 12, 2024". The current page (<https://docs.nvidia.com/cuda/eula/index.html>, "Last updated: January 26, 2026") has the same six sentences; it is a later text and not the one of the installed tools.

Still open after the comparison, and therefore not shipped: whether the CUDA EULA allows passing on what `ptxas` writes. The firmware is not shipped by the owner's decision, whatever section 1.1(d) allows.
