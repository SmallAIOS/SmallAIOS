# Original design, February 2026 (history)

**These documents are history. They do not describe the current state of
SmallAIOS and are not kept up to date.** They are the first design of the
kernel, written before most of the code, and are kept to show where decisions
came from.

They lived in `openspec/smallaios-kernel/` until December 2026. The change
[`openspec-layout-cleanup-v1`](../../../openspec/changes/) moved them here
without changing their text; some may carry a short note at the top that marks
them as history. Some links inside them were already broken. Use
`git log --follow <file>` to see their history.

Current requirements are in `openspec/specs/`, current documentation in
`docs/`. "Replaced by" below means that the listed spec or document covers the
subject today. It does not mean that every statement was taken over.

| File | Replaced by |
|------|-------------|
| [`proposal.md`](proposal.md) | [`README.md`](../../../README.md) and [`docs/architecture.md`](../../architecture.md) for the project overview; no replacement for the original motivation and scope |
| [`specs/01-kernel-core.md`](specs/01-kernel-core.md) | [`kernel-core`](../../../openspec/specs/kernel-core/spec.md), [`kernel-syscalls`](../../../openspec/specs/kernel-syscalls/spec.md); [`docs/scheduling-model.md`](../../scheduling-model.md) |
| [`specs/02-posix-compat.md`](specs/02-posix-compat.md) | [`posix-vfs`](../../../openspec/specs/posix-vfs/spec.md) for files; no replacement for threads, sockets, epoll, clocks and signals |
| [`specs/03-onnx-runtime.md`](specs/03-onnx-runtime.md) | [`onnx-runtime`](../../../openspec/specs/onnx-runtime/spec.md), [`onnx-cpu-execution`](../../../openspec/specs/onnx-cpu-execution/spec.md), [`onnx-quantized-operators`](../../../openspec/specs/onnx-quantized-operators/spec.md), [`gpu-resident-execution`](../../../openspec/specs/gpu-resident-execution/spec.md) |
| [`specs/04-ipc-messaging.md`](specs/04-ipc-messaging.md) | [`ipc-messaging`](../../../openspec/specs/ipc-messaging/spec.md), [`ipc-zenoh`](../../../openspec/specs/ipc-zenoh/spec.md); [`docs/inference-bus.md`](../../inference-bus.md) |
| [`specs/05-device-hal.md`](specs/05-device-hal.md) | Parts only: [`cuda-container-runtime`](../../../openspec/specs/cuda-container-runtime/spec.md), [`tegra-x1-platform`](../../../openspec/specs/tegra-x1-platform/spec.md), [`gicv2-interrupt-controller`](../../../openspec/specs/gicv2-interrupt-controller/spec.md), [`fs-block-device`](../../../openspec/specs/fs-block-device/spec.md), [`peripheral-uart`](../../../openspec/specs/peripheral-uart/spec.md); no replacement for the common HAL traits, x86-64 set-up, the bare-metal GPU driver and virtio network and console |
| [`specs/06-security-model.md`](specs/06-security-model.md) | [`security`](../../../openspec/specs/security/spec.md), [`kernel-security`](../../../openspec/specs/kernel-security/spec.md), [`auth-roles`](../../../openspec/specs/auth-roles/spec.md); [`docs/security/nist-800-53-ssp.md`](../../security/nist-800-53-ssp.md); no replacement for the threat table |
| [`specs/07-container-interface.md`](specs/07-container-interface.md) | [`docker-gpu-runtime`](../../../openspec/specs/docker-gpu-runtime/spec.md), [`cuda-container-runtime`](../../../openspec/specs/cuda-container-runtime/spec.md), [`ipc-messaging`](../../../openspec/specs/ipc-messaging/spec.md); no replacement for the Kubernetes, MicroVM and autoscaling parts |
| [`specs/08-crypto-hardware-security.md`](specs/08-crypto-hardware-security.md) | [`pqc-crypto`](../../../openspec/specs/pqc-crypto/spec.md), [`crypto-validation-policy`](../../../openspec/specs/crypto-validation-policy/spec.md), [`boot-integrity`](../../../openspec/specs/boot-integrity/spec.md); [`docs/crypto-validation.md`](../../crypto-validation.md), [`docs/boot-security-matrix.md`](../../boot-security-matrix.md) |
| [`specs/09-networking.md`](specs/09-networking.md) | [`networking`](../../../openspec/specs/networking/spec.md), [`dhcp-client`](../../../openspec/specs/dhcp-client/spec.md), [`static-ip-config`](../../../openspec/specs/static-ip-config/spec.md) |
| [`specs/10-hardware-platforms.md`](specs/10-hardware-platforms.md) | [`docs/jetson-quickstart.md`](../../jetson-quickstart.md), [`docs/bare-metal-deployment.md`](../../bare-metal-deployment.md) for the supported boards; no replacement for the platform tiers |
| [`specs/11-build-system.md`](specs/11-build-system.md) | [`just-task-runner`](../../../openspec/specs/just-task-runner/spec.md), [`ci-test-matrix`](../../../openspec/specs/ci-test-matrix/spec.md); [`CLAUDE.md`](../../../CLAUDE.md) (build commands and targets) |
| [`specs/12-safety-critical.md`](specs/12-safety-critical.md) | [`safety-critical`](../../../openspec/specs/safety-critical/spec.md); [`docs/misra-rust-policy.md`](../../misra-rust-policy.md) |
| [`specs/13-formal-verification.md`](specs/13-formal-verification.md) | [`formal-verification`](../../../openspec/specs/formal-verification/spec.md); [`formal/README.md`](../../../formal/README.md) |
| [`specs/14-documentation.md`](specs/14-documentation.md) | [`documentation`](../../../openspec/specs/documentation/spec.md), [`docs-site`](../../../openspec/specs/docs-site/spec.md), [`docs-ci-deploy`](../../../openspec/specs/docs-ci-deploy/spec.md) |
| [`specs/15-watchdog-realtime.md`](specs/15-watchdog-realtime.md) | [`kernel-core`](../../../openspec/specs/kernel-core/spec.md) (watchdog, scheduler and time budgets); [`docs/scheduling-model.md`](../../scheduling-model.md) |
| [`design/architecture.md`](design/architecture.md) | [`docs/architecture.md`](../../architecture.md), [`docs/architecture/README.md`](../../architecture/README.md); [`architecture-docs`](../../../openspec/specs/architecture-docs/spec.md) |
| [`design/boot-sequence.md`](design/boot-sequence.md) | [`kernel-core`](../../../openspec/specs/kernel-core/spec.md) (boot sequence) and, for the Jetson Orin, [`docs/jetson-orin-uefi-boot.md`](../../jetson-orin-uefi-boot.md) |
| [`design/clean-room-policy.md`](design/clean-room-policy.md) | [`docs/crypto-validation.md`](../../crypto-validation.md) for cryptography only; no replacement for the general policy (see the note below) |
| [`design/memory-model.md`](design/memory-model.md) | [`kernel-core`](../../../openspec/specs/kernel-core/spec.md) (allocators and tensor pool); no replacement for the GPU memory and NUMA parts |
| [`design/syscall-interface.md`](design/syscall-interface.md) | [`kernel-syscalls`](../../../openspec/specs/kernel-syscalls/spec.md); the numbers in force are in [`kernel/src/syscall/mod.rs`](../../../kernel/src/syscall/mod.rs) |
| [`tasks/phase-1-bootstrap.md`](tasks/phase-1-bootstrap.md) | No replacement. Never ticked off; later work is tracked per change in [`openspec/changes/`](../../../openspec/changes/) |
| [`tasks/phase-2-core-kernel.md`](tasks/phase-2-core-kernel.md) | No replacement. Never ticked off; later work is tracked per change in [`openspec/changes/`](../../../openspec/changes/) |
| [`tasks/phase-3-onnx-integration.md`](tasks/phase-3-onnx-integration.md) | No replacement. Never ticked off; later work is tracked per change in [`openspec/changes/`](../../../openspec/changes/) |
| [`tasks/phase-4-gpu-support.md`](tasks/phase-4-gpu-support.md) | No replacement. Never ticked off; later work is tracked per change in [`openspec/changes/`](../../../openspec/changes/) |
| [`tasks/phase-5-ipc-container.md`](tasks/phase-5-ipc-container.md) | No replacement. Never ticked off; later work is tracked per change in [`openspec/changes/`](../../../openspec/changes/) |

**Clean-room policy:** `design/clean-room-policy.md` is the only text of the
general policy (which sources contributors may use). Some of it no longer
matches the project, for example the statement that there are no external crate
dependencies. Whether the rest still applies is an open decision of the owner.
