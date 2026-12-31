# Design

## Context

The 30 misplaced specs are byte-identical to the deltas in the archived changes that introduced them, so nothing was edited after the wrong sync. No active change has a delta for any of them. See `proposal.md` for the motivation.

## Goals / Non-Goals

**Goals:** every accepted spec is visible to the CLI, passes `openspec validate`, and says plainly when its implementation is missing.

**Non-Goals:** changing, deleting or implementing requirements; renaming the numbered delta directories of `formal-proving-and-redteam-v1`.

## Decisions

- **Edit the main specs directly and set `skip_specs: true`.** Deltas would fail at archive time, because the requirements already exist in the main specs by then.
- **Move first, convert second, in separate commits.** Git then records pure renames and `git log --follow` keeps working.
- **Split long requirements only where the text allows it.** 15 specs still fail `openspec validate --specs --strict`, all with only the warning "requirement text is very long". A split there would leave a sentence without its subject, break up a table or list, need new scenarios, or collide with an active change that modifies the requirement.
- **Guard in the `Format Check` job.** It is a required check and runs on every pull request, so the guard can stop a merge. It uses only the Python standard library.
- **Keep outdated requirements and list them here.** Only the owner can decide whether a requirement or the code is wrong.
- **Point "update this document" tasks at the current specs.** Tasks in `formal-proving-and-redteam-v1` that would have edited the numbered files now name `formal-verification` and `safety-critical`. References to the threat table point to the history file, because nothing replaces that table.

## The `docker-gpu-runtime` merge

There were three texts: the February spec (CPU image, compose, local recipes, CI), the May spec already in `openspec/specs/` (Jetson), and an April change (`arm64-gpu-container-v1`) that modified the February spec but was never synced. The May spec fits the code and is unchanged. Its four additions come from the February text, with these differences:

| Text | Result | Reason |
|------|--------|--------|
| `make docker-local`, `docker-local-gpu`, `docker-local-clean` | Now `just` recipes; requirement renamed | The Makefile is gone (`just-task-runner`) |
| GPU service builds with `ENABLE_GPU=1` (February) | "with GPU features enabled" (April) | `docker-compose.yml` uses `Dockerfile.cuda` |
| `ENABLE_GPU=1` also enables `cuda` (April) | Not taken; February text kept | `Dockerfile` passes only `nvidia_gpu` |
| Builder target always x86-64 | Limited to x86-64 hosts | `Dockerfile` also builds ARM64 |
| Builder stage compiles "the workspace" | "the container binary" | `Dockerfile` builds only `-p smallaios-container` |
| Binary takes model path and configuration as arguments | Not taken | `container/src/main.rs` reads environment variables; the only arguments are `--health-check` and `--management-console` |
| ARM64 GPU image with musl and CUDA 12.x (April) | Not taken | `Dockerfile.cuda` uses glibc and CUDA 13.0.0 |
| `docker-build-gpu` runs on every push and PR (April) | Not taken | `ci.yml` runs it on schedule or by hand only |

## Split requirements

The old requirement keeps its name and the first part of its text.

| Spec | Old requirement | New requirements |
|------|-----------------|------------------|
| `audit-export-config-surface` | `/data/audit_export/immudb.toml` schema | Separate TLS and state-signing pins |
| `audit-export-config-surface` | Token keyfile at `/data/audit_export/immudb.token` | Token contents stay out of commands and audit records |
| `audit-export-config-surface` | Explicitly enabled normal container startup | Remote failures after container startup |
| `audit-export-immudb-client` | Native HTTP/2 TLS negotiation without client credentials | Initial TLS client-certificate request |
| `audit-export-immudb-client` | Clean-room immudb gRPC client over HTTP/2 + TLS 1.3 | HTTP/2 and gRPC subset; Trailers-only gRPC responses |
| `audit-export-immudb-client` | Immudb `verifiableSet` write path | Durable exporter state before batch acknowledgement |
| `audit-export-immudb-client` | Re-authentication after a transport failure | Rollback check on re-authentication after a transport failure |
| `audit-export-immudb-client` | Bounded protobuf aggregate messages | Shared allocation budget for nested protobuf collections |
| `audit-export-pipeline` | Audit ring fan-out tap | Non-blocking audit ring fan-out tap |
| `audit-export-pipeline` | Batching policy | Batch size under the wire limit; Batch interval timing |
| `codeql-suppression-policy` | Test-Vector Module Convention for Cryptographic KAT Data | CodeQL Exclusion of Test-Vector Modules |
| `console-login` | First-boot initial root setup | First-boot root record |
| `console-login` | Recovery skip-firstboot boot argument | Recovery boot argument with a pre-computed hash |
| `fs-block-device` | Per-op timeout and retry policy | No indefinite block retries |
| `fs-f2fs-readwrite` | F2FS read path | F2FS read compatibility with Linux |
| `fs-f2fs-readwrite` | Format on first boot when physical presence asserted | Halt on unformatted partition without physical presence |
| `ipc-zenoh` | Bearer-token authentication wrapper | Requests that fail authentication are rejected before dispatch |
| `mgmt-audit-log` | Hybrid rotation with hard failsafe | Total disk usage failsafe |
| `mgmt-audit-log` | Container service audit events | HTTP request summaries |
| `mgmt-audit-log` | Chain and numbering continue across rotated files | Start-up verifies the active file and its link to the newest archive |
| `mgmt-audit-log` | Rotation survives interruption and full disks | One process owns the audit directory |
| `mgmt-config-layout` | Per-file permission declaration | Loader refuses laxer modes |
| `mgmt-config-layout` | Per-file permission table — audit-export entries | Loader refuses laxer modes on audit-export files |
| `mgmt-config-model` | Apply lifecycle | Failed or interrupted writes leave the configuration unchanged |
| `onnx-cpu-execution` | Node Attribute Propagation | Shared Attribute Parsers for CPU and CUDA Dispatch; Conv Attribute Propagation; Unsupported Attribute Values Are Rejected |
| `onnx-runtime` | Device-Resident Hybrid Execution Mode | Tensor Residency Tracking in Hybrid Mode |
| `onnx-runtime` | CUDA Grouped Convolution Support | cuDNN Group Count Is Set Before Algorithm Selection |
| `onnx-runtime` | Multi-Stream Overlap Mode | Single-Stream Execution Is the Default |
| `onnx-runtime` | Session Configuration Is Validated Eagerly at Construction | SessionConfig::validate Is the Single Validation Authority |
| `peripheral-uart` | Per-read echo and raw mode options | Echo-off and raw reads; Read options are not kept between reads |
| `posix-vfs` | /models/ becomes a merged view when overlay feature is enabled | /models/ stays a direct squashfs mount when overlay feature is disabled |
| `security` | Argon2id KDF | Argon2id SIMD shims; Argon2id API |
| `security-ecdsa-p256-verify` | ECDSA-P256 Verify Module Is a Verify-Only Layer-0 Primitive | ECDSA-P256 Verification Adds No External Dependency |
| `security-ecdsa-p256-verify` | Wycheproof Corpus Replay | Wycheproof Verdicts Match |
| `security-rsa-pss-verify` | RSA-PSS Verify Module Is a Verify-Only Layer-0 Primitive | RSA-OAEP and RSA-PKCS#1 v1.5 Are Not Supported; RSA-PSS Module Placement and Dependencies |
| `tls-client-cert-chain` | Minimal X.509v3 DER parser | Certificates the parser rejects |
| `tls-client-record-layer` | TLS 1.3 record framing | Oversized records are rejected before allocation |
| `tls-client-record-layer` | AEAD-protected application records use the negotiated cipher suite | AEAD authentication failure is reported without plaintext |
| `tls-client-trust-store` | PEM bundle loader | PEM bundles the loader refuses |

## Requirements that the code does not meet

Found by reading the code on 2026-12-30, without building or running it. Register values were not compared with the Tegra manual, and nothing was tested on hardware.

### Security

| Spec | Requirement | Evidence |
|------|-------------|----------|
| `boot-integrity` | ONNX model signature verification | `onnx-rt/src/model_verify.rs`, `verify_model_data`: a file with the signature marker returns `Verified` without a signature check. The policy is always the default, `WarnOnly` (`session.rs`, `load_model`). `check_model_integrity` has no caller. |
| `boot-integrity` | Measurement log, kernel self-check | `measure_kernel`, `measure_dtb` and `with_boot_measurement_log` have no caller outside `kernel/src` and tests. No arch crate enables `verified-boot`. Nothing seals the log or offers it over IPC. |
| `boot-security-matrix` | Matrix says what SmallAIOS integrates | `docs/boot-security-matrix.md` calls the kernel and model checks "SmallAIOS-verified" and the DTB "measured"; the two rows above contradict this. |

### Implementation missing or not connected

| Spec | Evidence |
|------|----------|
| `xhci-host` | `usb/src/xhci/controller.rs`: `init` only sets a flag; transfers return success without moving data. No PCIe search, no MSI-X. |
| `usb-core` | Depends on `xhci-host`. `SET_ADDRESS` is not sent, the 5-second timeout constant is unused, a failed port is not disabled, drivers are not notified. No clean-room attestation document found. |
| `usb-gadget` | No type implements `UsbDeviceController`. No interface association descriptors; string indexes other than 0 are rejected; no bus events. |
| `usb-inference-gadget` | Message format and request tracker only; no Zenoh, DMA or model call. |
| `hackrf-driver`, `pluto-sdr-driver` | Encoders, parsers and state only; from the `usb` crate the `sdr` sources use nothing but the error type. |
| `sdr-onnx-pipeline` | No ONNX call and no Zenoh. The configuration has no device, model path, sample rate or frequency. |
| `rtl8169-ethernet` | Driver exists; no caller creates it, and no code matches the device IDs. |
| `dhcp-client` | No UDP and no interface set-up. After expiry the client stops in `Expired` instead of starting again. Only two of the three retries can happen: waits of 2, 4 and 8 s exceed the 10 s limit. |
| `static-ip-config` | Values are only stored. `NET_STATIC_*` does not exist; the defaults are constants. |
| `gicv2-interrupt-controller` | No caller. `lib.rs` prints "Interrupts stay off: no GICv2 interrupt path yet". The GICv3 functions are named `icc_iar` and `icc_eoir`, so the "same API" requirement is not met. |

### Partly met or overtaken

| Spec | Evidence |
|------|----------|
| `arm64-image-header` | `image_size` is always 0. The header has its own section, `.text.image_header`, before `.text.boot`; therefore `.text.boot` starts 64 bytes after the address in `tegra-x1-platform`. |
| `tegra-pcie-controller` | Address registers are read, never assigned. `enable_bus_mastering` has no caller. |
| `tegra-dc` | Access before start-up gives no error, the clock wait is a fixed delay, and `dc_disable` does not wait for the frame to end. |
| `tegra-sor-hdmi` | Only 1080p60 and 720p60 have a clock setting; other modes get the 1080p clock. |
| `tegra-edid` | The time limit is a loop count, not 100 ms. |
| `framebuffer-console` | The ONNX demo stage runs after the console start but prints with `uart::puts` only (`onnx_demo.rs`). |
| `sdcard-image-builder` | `make` is now `just`. The DTB is `tegra210-smallaios.dtb`, built from the project's own source and not stored in git, instead of a stored `tegra210-p3450-0000.dtb`. |
| `qemu-dev-workflow` | `make` is now `just`; `docs/local-testing.md` still says `make`. Only the x86 recipes have a log file and the telnet monitor. Their log is a second `-serial` option, that is a second serial port, so it should not contain the console text (not tried). |
| `vmware-image` | `make` is now `just`; otherwise met. |
| `onnx-operator-complexity` | `BroadcastIter` does not exist; `op_add` uses helper functions, `op_softmax` and `op_reshape` need no broadcast. `op_conv` has a new parameter. |
| `bus-complexity` | `ModeCodeProcessor` is `ModeCodeHandler`; `broadcast_response()` is `broadcast_or_status()`. |
| `kernel-complexity` | The allocator helpers exist but are not joined with `or_else`. |
| All six `*-complexity` specs | The functions were split as required; their complexity was not measured here. "No public API changes" and "(currently N)" described one refactoring and do not suit a permanent spec. |

`tegra-x1-platform` is otherwise met; no gaps were found in `crypto-complexity`, `network-complexity` and `posix-complexity` beyond the last row.

### Specs that were already in `openspec/specs/`

The most important ones only; found by reading and searching the code.

| Spec | Evidence |
|------|----------|
| `pqc-crypto`, `boot-integrity` | Model signatures: see the first row under Security. |
| `ipc-messaging` | `ipc/src/tls.rs` sends zero-filled random and verify data and sets `peer_verified` for any Finished message. |
| `pqc-crypto` | AES is not constant-time: `security/src/crypto/aes_gcm.rs` indexes `SBOX` with secret bytes, although its module comment says "bitsliced or table-less". |
| `auth-roles`, `kernel-syscalls` | `current_role()` in `kernel/src/syscall/mod.rs` always returns `None`, and only a test calls `set_auth_gate_enabled`. |
| `crypto-validation-policy` | No official vectors for SHAKE256, ML-KEM-768 and ML-DSA-65; `rsa_pss_test_vectors.rs` was generated with LibreSSL. `docs/crypto-validation.md` still lists Ed25519 as a gap, but `ed25519.rs` replays three RFC 8032 vectors. |
| `tls-client-handshake` | RSA keys of at least 3072 bits are required for `rsa_pss_rsae_sha256`; `security/src/crypto/rsa_pss.rs` accepts 2048 and `tls-client` does not check. |
| `fs-overlay-integrity` | Stricter than the spec: with `require_signed = false`, `verify_load` refuses an invalid signature, the spec calls it non-fatal. `pqc-cnsa2-migration-v1` plans to change the spec to match. |
| `kernel-core` | `kernel_main` in `arch/x86_64/src/lib.rs` reads the memory map, prints and halts. |
| `coverage-unit-tests` | Eleven memory-mapped drivers in `peripheral/src` have a `read_reg` that always returns `MmioError`, so they cannot reach hardware. |
| `fs-squashfs-readonly` | `fs/src/squashfs/decompress/zstd.rs` returns `Unsupported` for Huffman literals, which ordinary zstd images use. |
| `formal-verification` | The TLA+ and SPIN jobs have `continue-on-error: true`, no workflow runs Lean, and `formal/lean4/CapabilityNonForgery.lean` line 144 has a `sorry`. |
| `safety-critical` | No workflow measures MC/DC. |

### Seen on the way

- `onnx-rt` does not compile with `cuda` and `safetensors` together: the constructor at `onnx-rt/src/session.rs:1250` does not set `input_shapes` (E0063). No CI group builds the two together. This needs its own fix.

- The `smallaios` compose service is always unhealthy: its image is `FROM scratch`, without the shell and `curl` that the health check calls, and the check asks for `/health` while the server offers `/healthz`.
- `IqRingBuffer::write` (`sdr/src/pipeline.rs`) reads the read index once. A call that writes past the full mark by more than one sample can leave the buffer looking empty.

## Risks / Trade-offs

- [Readers take the moved specs as proof that a feature exists] → the Purpose of each affected spec says what is missing.
- [Other branches still edit files at the old paths] → Git follows the renames at merge; new files under `openspec/smallaios-kernel/` would have to be moved by hand.

- [`pqc-cnsa2-migration-v1` modifies "Crypto Primitives Replay an Official Test Corpus" and renames "Optional ML-DSA-65 signature sidecar", both with the full old text] → these two requirements are not split. Other active changes that modify a main requirement were compared by script; no other split requirement is affected.
- [Task 4.13 of `pqc-cnsa2-migration-v1` names `openspec/smallaios-kernel/specs/boot-integrity`] → change it to `openspec/specs/boot-integrity` when that branch is merged.
- [A branch that adds files to `openspec/smallaios-kernel/` or archives a change without a Purpose] → the CI check names the file and says what to do.

## Open Questions

- Which of the requirements above should be removed, and which should be implemented?
- Does the general clean-room policy still apply? Its only text is now in the history directory.
- `formal-proving-and-redteam-v1` has deltas named `06-security-model`, `08-crypto-hardware-security`, `12-safety-critical` and `13-formal-verification`. No main specs with these names exist, so its MODIFIED requirements have no target. Should they use the current capability names?
