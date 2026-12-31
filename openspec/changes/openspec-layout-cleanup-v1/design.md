# Design

## Context

The 30 misplaced specs are byte-identical to the deltas in the archived changes that introduced them, so nothing was edited after the wrong sync. No active change has a delta for any of them. See `proposal.md` for the motivation.

## Goals / Non-Goals

**Goals:** every accepted spec is visible to the CLI, passes `openspec validate --strict`, and says plainly when its implementation is missing.

**Non-Goals:** changing, deleting or implementing requirements; filling the placeholder Purposes of the specs that were already in `openspec/specs/`; renaming the numbered delta directories of `formal-proving-and-redteam-v1`.

## Decisions

- **Edit the main specs directly and set `skip_specs: true`.** Deltas would fail at archive time, because the requirements already exist in the main specs by then.
- **Move first, convert second, in separate commits.** Git then records pure renames and `git log --follow` keeps working.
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
| Binary takes model path and configuration as arguments | Not taken | `container/src/main.rs` reads environment variables; the only arguments are `--health-check` and `--management-console` |
| ARM64 GPU image with musl and CUDA 12.x (April) | Not taken | `Dockerfile.cuda` uses glibc and CUDA 13.0.0 |
| `docker-build-gpu` runs on every push and PR (April) | Not taken | `ci.yml` runs it on schedule or by hand only |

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

### Seen on the way

- The `smallaios` compose service is always unhealthy: its image is `FROM scratch`, without the shell and `curl` that the health check calls, and the check asks for `/health` while the server offers `/healthz`.
- `IqRingBuffer::write` (`sdr/src/pipeline.rs`) reads the read index once. A call that writes past the full mark by more than one sample can leave the buffer looking empty.

## Risks / Trade-offs

- [Readers take the moved specs as proof that a feature exists] → the Purpose of each affected spec says what is missing.
- [Other branches still edit files at the old paths] → Git follows the renames at merge; new files under `openspec/smallaios-kernel/` would have to be moved by hand.

## Open Questions

- Which of the requirements above should be removed, and which should be implemented?
- Does the general clean-room policy still apply? Its only text is now in the history directory.
- `formal-proving-and-redteam-v1` has deltas named `06-security-model`, `08-crypto-hardware-security`, `12-safety-critical` and `13-formal-verification`. No main specs with these names exist, so its MODIFIED requirements have no target. Should they use the current capability names?
