# SmallAIOS Build System
# Apache-2.0 License

set shell := ["bash", "-euo", "pipefail", "-c"]

cargo := "cargo"
docker := "docker"
qemu_x86 := "qemu-system-x86_64"
qemu_arm := "qemu-system-aarch64"
qemu_rv := "qemu-system-riscv64"

# Printed by every recipe that starts the x86-64 kernel.
x86_no_boot_note := "NOTE: no boot of the x86-64 kernel is recorded. Expect this to fail: QEMU's -kernel accepts a 64-bit file only with a PVH header, which this file does not have, and its entry code expects 64-bit mode. See docs/local-testing.md, 'QEMU Bare-Metal Boot'. The AArch64 kernel boots: just run-arm."

# build-std flags for bare-metal targets (no_std needs core/alloc rebuilt)
build_std := "-Z build-std=core,compiler_builtins,alloc -Z build-std-features=compiler-builtins-mem"

max_kernel_size_mb := "15"

# Host-testable crates for module-level analysis
host_crates := "smallaios-kernel smallaios-security smallaios-compute smallaios-sched-types smallaios-onnx-rt smallaios-ipc smallaios-net smallaios-posix smallaios-container smallaios-bus smallaios-peripheral smallaios-usb smallaios-sdr smallaios-bench smallaios-auth smallaios-mgmt smallaios-fs smallaios-audit-export smallaios-tls-client"

# === Container Mode (Library OS) ===

# Build container image for x86_64
build-container-x86 gpu="":
    {{cargo}} build --release --target x86_64-unknown-linux-musl -p smallaios-container {{ if gpu != "" { "--features nvidia_gpu" } else { "" } }}

# Build container image for ARM64
build-container-arm gpu="":
    {{cargo}} build --release --target aarch64-unknown-linux-musl -p smallaios-container {{ if gpu != "" { "--features nvidia_gpu" } else { "" } }}

# === Kernel Mode (VM / Bare Metal) ===

# Build x86-64 kernel (release)
build-kernel-x86:
    {{cargo}} build --release --target x86_64-unknown-none -p smallaios-arch-x86_64 {{build_std}}

# Build AArch64 kernel (release, qemu-virt) — links against `linker.ld`.
#
# RUSTFLAGS matches CI (`build-aarch64` / `aarch64-qemu-smoke`) byte-for-byte:
# `-D warnings -C link-arg=-Tarch/aarch64/linker.ld`. A clean local build is
# therefore a clean CI build. Setting via env (rather than relying on
# `[target.aarch64-unknown-none].rustflags` in `.cargo/config.toml`) also
# dodges a cargo quirk: under `-Z build-std`, config-file rustflags get
# doubled into the final bin's rustc invocation, which makes rust-lld load
# `linker.ld` twice and emit overlapping section file offsets.
build-kernel-arm:
    RUSTFLAGS="-D warnings -C link-arg=-Tarch/aarch64/linker.ld" {{cargo}} build --release --target aarch64-unknown-none -p smallaios-arch-aarch64 {{build_std}}

# Build AArch64 kernel for Jetson Orin family (Tegra234) — links against
# `linker-tegra234.ld`. The .cargo/config.toml unconditionally passes
# `-Tarch/aarch64/linker.ld` (qemu-virt's address 0x40080000) to every
# `aarch64-unknown-none` build, which would link the kernel at the wrong
# DRAM address for an Orin (0x80080000). RUSTFLAGS env override replaces
# the config rustflags entirely so only `linker-tegra234.ld` ends up in
# the rust-lld invocation. Always invoke this recipe (or set RUSTFLAGS
# manually) when building with `--features tegra234`; a bare
# `cargo build --features tegra234` will silently link at the wrong
# address.
#
# The Tegra X1 (Jetson Nano) build lives further down at `build-kernel-jetson`
# (it has `dtb-jetson` as a dep + does an `objcopy -O binary` to produce
# `Image` — kept separate to preserve that pipeline).
build-kernel-tegra234:
    RUSTFLAGS="-D warnings -C link-arg=-Tarch/aarch64/linker-tegra234.ld" {{cargo}} build --release --target aarch64-unknown-none -p smallaios-arch-aarch64 --no-default-features --features tegra234 {{build_std}}

# Build SmallAIOS as a UEFI loadable (.efi PE/COFF) for Jetson Orin family.
# Uses `aarch64-unknown-uefi` target (rust's built-in PE/COFF emission, no
# custom linker script). The `smallaios-uefi` bin's `required-features =
# ["tegra234"]` ensures it's only built when tegra234 is enabled. Output:
# `target/aarch64-unknown-uefi/release/smallaios-uefi.efi`.
#
# Sub-PR 2c: produces the .efi but `efi_main` halts after locating the DTB
# (no ExitBootServices yet). Sub-PR 2d adds the real ExitBootServices +
# kernel_main handoff alongside the TCU UART driver. See task 2.9.
build-kernel-uefi:
    RUSTFLAGS="-D warnings" {{cargo}} build --release --target aarch64-unknown-uefi -p smallaios-arch-aarch64 --bin smallaios-uefi --no-default-features --features tegra234,boot-screen {{build_std}}

# The same with a language model on the CPU (OpenSpec
# orin-baremetal-llm-cpu-v1). The runtime is built for speed, all else for size.
build-kernel-uefi-llm:
    RUSTFLAGS="-D warnings" {{cargo}} build --release --target aarch64-unknown-uefi -p smallaios-arch-aarch64 --bin smallaios-uefi --no-default-features --features tegra234,boot-screen,llm --config 'profile.release.package.smallaios-onnx-rt.opt-level=3' {{build_std}}

# The same kernel with the first look at the Orin's GPU (orin-ga10b-compute-v1).
# It touches the GPU only if `\gpu\step.txt` on the stick says so: see "First
# look at the GPU" in docs/jetson-orin-uefi-boot.md. Output: build/smallaios-gpu.efi
build-kernel-uefi-gpu:
    RUSTFLAGS="-D warnings" {{cargo}} build --release --target aarch64-unknown-uefi -p smallaios-arch-aarch64 --bin smallaios-uefi --no-default-features --features tegra234,boot-screen,orin-gpu {{build_std}}
    mkdir -p build && cp target/aarch64-unknown-uefi/release/smallaios-uefi.efi build/smallaios-gpu.efi

# The same kernel with the read-only probe of the network chip's PCIe port
# (orin-ethernet-rtl8168-v1). For a visit with someone beside the board.
# Output: build/smallaios-pcie-probe.efi
build-kernel-uefi-pcie-probe:
    RUSTFLAGS="-D warnings -C link-arg=/Brepro" {{cargo}} build --release --target aarch64-unknown-uefi -p smallaios-arch-aarch64 --bin smallaios-uefi --no-default-features --features tegra234,boot-screen,pcie-probe {{build_std}}
    mkdir -p build && cp target/aarch64-unknown-uefi/release/smallaios-uefi.efi build/smallaios-pcie-probe.efi

# Two images for the visit that tries to keep that port on (the same change,
# design D2, way B), for a board with someone beside it. Both are the probe
# above and also look for five minutes whether anything still writes to UEFI's
# old memory. The first one makes UEFI leave the port, USB and more switched
# on, by an entry in memory only. The second one does not: the comparison.
# Output: build/smallaios-pcie-keep.efi and build/smallaios-pcie-watch.efi
build-kernel-uefi-pcie-keep: (_uefi-pcie "keep" "pcie-keep") (_uefi-pcie "watch" "memory-watch")

_uefi-pcie NAME FEATURE:
    RUSTFLAGS="-D warnings -C link-arg=/Brepro" {{cargo}} build --release --target aarch64-unknown-uefi -p smallaios-arch-aarch64 --bin smallaios-uefi --no-default-features --features tegra234,boot-screen,model-files,{{FEATURE}} {{build_std}}
    mkdir -p build && cp target/aarch64-unknown-uefi/release/smallaios-uefi.efi build/smallaios-pcie-{{NAME}}.efi

# Both in one: the GPU steps up to 10, in which the language model on the stick
# answers with its matrix products on the GPU. Output: build/smallaios-gpu-llm.efi
build-kernel-uefi-gpu-llm:
    RUSTFLAGS="-D warnings -C link-arg=/Brepro" {{cargo}} build --release --target aarch64-unknown-uefi -p smallaios-arch-aarch64 --bin smallaios-uefi --no-default-features --features tegra234,boot-screen,orin-gpu,llm --config 'profile.release.package.smallaios-onnx-rt.opt-level=3' {{build_std}}
    mkdir -p build && cp target/aarch64-unknown-uefi/release/smallaios-uefi.efi build/smallaios-gpu-llm.efi

# The same with the stages of orin-llm-speed-v1 that only read: the board's
# rates (T0) and the module's power sensor (T1). Each runs only with its line
# in `\gpu\stage.txt` on the stick; without that file this kernel does what
# build/smallaios-gpu-llm.efi does. Output: build/smallaios-rates-llm.efi
build-kernel-uefi-rates-llm:
    RUSTFLAGS="-D warnings -C link-arg=/Brepro" {{cargo}} build --release --target aarch64-unknown-uefi -p smallaios-arch-aarch64 --bin smallaios-uefi --no-default-features --features tegra234,boot-screen,orin-rates,llm --config 'profile.release.package.smallaios-onnx-rt.opt-level=3' {{build_std}}
    mkdir -p build && cp target/aarch64-unknown-uefi/release/smallaios-uefi.efi build/smallaios-rates-llm.efi

# The same, measuring: stage S0 of orin-llm-speed-v1. It prints the time of each
# part of a GPU launch and of each kind of CPU operator, and changes nothing else.
# For measuring visits only. Output: build/smallaios-times-llm.efi
build-kernel-uefi-times-llm:
    RUSTFLAGS="-D warnings -C link-arg=/Brepro" {{cargo}} build --release --target aarch64-unknown-uefi -p smallaios-arch-aarch64 --bin smallaios-uefi --no-default-features --features tegra234,boot-screen,orin-rates,llm,launch-times --config 'profile.release.package.smallaios-onnx-rt.opt-level=3' {{build_std}}
    mkdir -p build && cp target/aarch64-unknown-uefi/release/smallaios-uefi.efi build/smallaios-times-llm.efi

# The release archive for the Jetson Orin NX: the kernel of
# `build-kernel-uefi-gpu-llm` as EFI/BOOT/BOOTAA64.EFI, a README and the
# licences. The script builds the kernel, packs it and fails if the archive
# holds anything else (GPU firmware, a compiled GPU kernel, a model). CI and
# the release workflow call the same script (ci/release-files.toml).
# Output: build/orin-archive/smallaios-orin-nx-v<VERSION>.zip
orin-archive VERSION:
    python3 scripts/orin_archive.py build --version {{VERSION}}

# Check an Orin NX archive from anywhere, for example a downloaded one.
orin-archive-check ARCHIVE:
    python3 scripts/orin_archive.py check {{ARCHIVE}}

# Build a bootable FAT32 USB image with `smallaios-uefi.efi` at the
# UEFI fallback path (`EFI/BOOT/BOOTAA64.EFI`). Default size 256 MB,
# override via `SIZE_MB=N`. Output: `build/smallaios-jetson-usb.img`.
#
# Cross-platform via `mtools` (no root, no loopback mount): `mformat`
# creates the FAT32 filesystem inside the image file and `mcopy`
# drops files in. Install once on the build host:
#   - macOS:  brew install mtools
#   - Debian: sudo apt install mtools
#
# The image is a "superfloppy" FAT32 (no MBR partition table). UEFI
# accepts both partitioned and superfloppy formats per the spec; for
# Jetson Orin the simpler superfloppy works. The recipe ends with a
# friendly hint about the `dd` command — `dd` to the USB stick is a
# separate manual step (intentionally not in the recipe so we never
# accidentally write to the wrong device). See
# `docs/jetson-orin-uefi-boot.md` for the full deploy procedure.
build-jetson-usb-image SIZE_MB="256": build-kernel-uefi
    #!/usr/bin/env bash
    set -euo pipefail
    if ! command -v mformat >/dev/null 2>&1 || ! command -v mcopy >/dev/null 2>&1; then
        echo "ERROR: mtools (mformat/mcopy) not found." >&2
        echo "  macOS:  brew install mtools" >&2
        echo "  Debian: sudo apt install mtools" >&2
        exit 1
    fi
    mkdir -p build
    IMG=build/smallaios-jetson-usb.img
    EFI=target/aarch64-unknown-uefi/release/smallaios-uefi.efi
    [ -f "$EFI" ] || { echo "ERROR: $EFI not found (expected from build-kernel-uefi)" >&2; exit 1; }
    # Create a fresh sparse image of the requested size.
    rm -f "$IMG"
    dd if=/dev/zero of="$IMG" bs=1M count={{SIZE_MB}} status=none
    # Format as FAT32. `-F`: FAT32. `-i <file>`: operate on the image
    # file instead of a device. `::` is mtools' syntax for "the root
    # of the (only) drive in this image."
    mformat -F -v SMALLAIOS -i "$IMG" ::
    # Lay out EFI/BOOT/ and drop the .efi at the standard fallback
    # path UEFI walks when no explicit boot option is selected.
    mmd -i "$IMG" ::/EFI
    mmd -i "$IMG" ::/EFI/BOOT
    mcopy -i "$IMG" "$EFI" ::/EFI/BOOT/BOOTAA64.EFI
    echo ""
    echo "Created $IMG ({{SIZE_MB}} MB)"
    echo ""
    echo "To deploy to a USB stick (REPLACE /dev/sdX with your stick — confirm via lsblk on Linux"
    echo "or 'diskutil list' on macOS, dd to the wrong device will overwrite it!):"
    echo "  sudo dd if=$IMG of=/dev/sdX bs=4M status=progress conv=fdatasync"
    echo ""
    echo "Then plug the stick into the Orin, power-cycle, hammer Esc/F11 for the UEFI menu."

# Build RISC-V kernel (release)
build-kernel-riscv:
    {{cargo}} build --release --target riscv64gc-unknown-none-elf -p smallaios-arch-riscv64 {{build_std}}

# Build x86-64 kernel (debug)
build-kernel-x86-debug:
    {{cargo}} build --target x86_64-unknown-none -p smallaios-arch-x86_64 {{build_std}}

# Build AArch64 kernel (debug)
# Same env-var-RUSTFLAGS rationale as `build-kernel-arm` (see comment there)
# but without `-D warnings` — debug iteration shouldn't fail on a transient
# warning. Promote to release before pushing if you want the CI-strict gate.
build-kernel-arm-debug:
    RUSTFLAGS="-C link-arg=-Tarch/aarch64/linker.ld" {{cargo}} build --target aarch64-unknown-none -p smallaios-arch-aarch64 {{build_std}}

# Build RISC-V kernel (debug)
build-kernel-riscv-debug:
    {{cargo}} build --target riscv64gc-unknown-none-elf -p smallaios-arch-riscv64 {{build_std}}

# === Run in QEMU ===

# Start the x86-64 kernel in QEMU. No boot of this kernel is recorded.
run-x86: build-kernel-x86
    @mkdir -p build
    @echo "{{x86_no_boot_note}}"
    {{qemu_x86}} -machine q35 -cpu max -m 512M -nographic \
        -kernel target/x86_64-unknown-none/release/smallaios-x86_64 \
        -serial stdio -serial file:build/serial.log \
        -monitor telnet:localhost:4444,server,nowait
    @echo "QEMU monitor: telnet localhost 4444"

# Boot AArch64 kernel in QEMU. gic-version=3 gives the kernel the interrupt
# controller it drives; without it the kernel boots but skips interrupts.
# Quit with Ctrl-A then X.
run-arm: build-kernel-arm
    {{qemu_arm}} -machine virt,gic-version=3 -cpu cortex-a72 -m 512M -nographic \
        -kernel target/aarch64-unknown-none/release/smallaios-aarch64 \
        -serial mon:stdio

# Boot RISC-V kernel in QEMU
run-riscv: build-kernel-riscv
    QEMU_RISCV={{qemu_rv}} scripts/run-qemu-riscv.sh

# Start x86-64 QEMU with GDB stub (paused, port 1234)
debug-x86: build-kernel-x86-debug
    @mkdir -p build
    @echo "{{x86_no_boot_note}}"
    @echo "Starting QEMU with GDB stub on port 1234 (paused)..."
    @echo "Connect GDB: gdb -x .gdbinit-x86 target/x86_64-unknown-none/debug/smallaios-x86_64"
    @echo "QEMU monitor: telnet localhost 4444"
    {{qemu_x86}} -machine q35 -cpu max -m 512M -nographic \
        -s -S \
        -kernel target/x86_64-unknown-none/debug/smallaios-x86_64 \
        -serial stdio -serial file:build/serial-debug.log \
        -monitor telnet:localhost:4444,server,nowait

# Boot x86-64 with virtio-net (port 8080 forwarded)
run-x86-net: build-kernel-x86
    @mkdir -p build
    @echo "{{x86_no_boot_note}}"
    @echo "Starting QEMU with virtio-net (port 8080 forwarded)..."
    @echo "QEMU monitor: telnet localhost 4444"
    {{qemu_x86}} -machine q35 -cpu max -m 512M -nographic \
        -kernel target/x86_64-unknown-none/release/smallaios-x86_64 \
        -device virtio-net-pci,netdev=net0 \
        -netdev user,id=net0,hostfwd=tcp::8080-:8080 \
        -serial stdio -serial file:build/serial-net.log \
        -monitor telnet:localhost:4444,server,nowait

# === VMware ===

# Create VMware x86 image
vmware-x86: build-kernel-x86
    ./scripts/make-vmware-x86.sh

# === Docker ===

# Build multi-arch Docker image
docker-build:
    {{docker}} buildx build --platform linux/amd64,linux/arm64 \
        -t smallaios/runtime:latest .

# Build GPU-enabled Docker image (NVIDIA CUDA runtime)
docker-build-gpu:
    {{docker}} build -f Dockerfile.cuda -t smallaios/runtime:gpu .

# Build Jetson Orin Docker image (NVIDIA L4T JetPack 6 base, cc_87)
docker-build-jetson:
    {{docker}} build -f Dockerfile.jetson -t smallaios/runtime:jetson .

# Build Jetson Orin slim image (l4t-cuda runtime + cuDNN, ~4 GB vs ~9.8 GB)
docker-build-jetson-slim:
    {{docker}} build -f Dockerfile.jetson.slim -t smallaios/runtime:jetson-slim .

# Build and push multi-arch Docker image
docker-push:
    {{docker}} buildx build --platform linux/amd64,linux/arm64 \
        -t smallaios/runtime:latest --push .

# Run local Docker dev environment
docker-local:
    docker compose up --build

# Run local Docker with GPU profile
docker-local-gpu:
    docker compose --profile gpu up --build

# Run local Docker with Jetson profile (ARM64 + Tegra Orin GPU)
docker-local-jetson:
    docker compose --profile jetson up --build

# Run local Docker with Jetson slim profile (~3 GB image)
docker-local-jetson-slim:
    docker compose --profile jetson-slim up --build

# Smoke-test the Jetson GPU image end-to-end (build + boot + GPU init + /v1/inference).
# Run this on a Jetson Orin Nano / NX / AGX with NVIDIA Container Runtime installed.
# Pass variant=slim to test Dockerfile.jetson.slim instead of the default.
test-jetson-gpu variant="":
    ./scripts/test-jetson-gpu.sh {{variant}}

# === Jetson unikernel (KVM-on-L4T smoke test) ===

# Boot the AArch64 unikernel under KVM on a Jetson Orin (Phase 1).
#
# Two execution modes:
#   - SSH_HOST given (recommended): cross-build locally, scp to the Jetson,
#     run qemu+KVM there. Use this from a Mac / x86 dev box.
#   - SSH_HOST empty: build and run locally. Use this when the recipe is
#     invoked on the Jetson itself (Rust toolchain must be present locally).
#
# The kernel boots on real Cortex-A78AE cores via -accel kvm; peripherals
# come from QEMU virt (PL011 UART, GICv3, virtio). See docs/jetson-kvm-quickstart.md.
#
# Prerequisites on the Jetson runner:
#   - qemu-system-aarch64 (apt install qemu-system-arm)
#   - /dev/kvm accessible (member of `kvm` group; see quickstart)
run-jetson-kvm SSH_HOST="" KERNEL_PATH="target/aarch64-unknown-none/release/smallaios-aarch64": build-kernel-arm
    #!/usr/bin/env bash
    set -euo pipefail
    KERNEL="{{KERNEL_PATH}}"
    if [ ! -f "$KERNEL" ]; then
        # Exit code 10 mirrors `build failed` in scripts/test-jetson-kvm.sh.
        echo "Kernel artifact not found: $KERNEL" >&2
        exit 10
    fi
    if [ -n "{{SSH_HOST}}" ]; then
        echo "[jetson-kvm] Copying $KERNEL to {{SSH_HOST}}:~/"
        scp "$KERNEL" "{{SSH_HOST}}:~/"
        REMOTE_BIN="~/$(basename "$KERNEL")"
        echo "[jetson-kvm] Running on {{SSH_HOST}}: qemu-system-aarch64 -accel kvm -cpu host"
        ssh "{{SSH_HOST}}" "qemu-system-aarch64 \
            -M virt,gic-version=3 -cpu host -accel kvm -m 1G -nographic \
            -kernel $REMOTE_BIN -serial mon:stdio"
    else
        echo "[jetson-kvm] Local mode (assuming we're on the Jetson)"
        # Exit codes mirror scripts/test-jetson-kvm.sh:
        #   21 = /dev/kvm missing or not accessible (the same code the smoke
        #        script uses, so callers can treat them uniformly).
        if [ ! -c /dev/kvm ]; then
            echo "ERROR: /dev/kvm not present. Phase 1 requires KVM (built into JetPack 6 kernel)." >&2
            exit 21
        fi
        if [ ! -r /dev/kvm ] || [ ! -w /dev/kvm ]; then
            echo "ERROR: /dev/kvm not accessible. Run: sudo usermod -aG kvm \$USER && re-login" >&2
            exit 21
        fi
        qemu-system-aarch64 \
            -M virt,gic-version=3 -cpu host -accel kvm -m 1G -nographic \
            -kernel "$KERNEL" -serial mon:stdio
    fi

# Smoke-test the Jetson unikernel KVM boot end-to-end (Phase 1 acceptance).
# See scripts/test-jetson-kvm.sh for assertion details and exit codes.
test-jetson-kvm SSH_HOST="":
    ./scripts/test-jetson-kvm.sh "{{SSH_HOST}}"

# Clean local Docker resources
docker-local-clean:
    docker compose down --rmi local --volumes

# === Dev Setup ===

# Install git pre-commit hooks (run once after clone)
setup-hooks:
    git config core.hooksPath .githooks
    @echo "Pre-commit hooks installed (.githooks/pre-commit)"
    @echo "Hooks run: cargo fmt, clippy, geiger, audit, semver-checks, cycles"

# Run all pre-commit checks manually (same as the hook runs)
check: fmt-check clippy
    @echo "=== Core checks passed ==="

# Run full safety-critical audit (slower, pre-merge)
audit:
    @echo "=== Safety-critical audit ==="
    @echo "[1/6] cargo-deny (supply chain)"
    cargo deny check
    @echo "[2/6] cargo-audit (CVE check)"
    cargo audit
    @echo "[3/6] cargo-geiger (unsafe report)"
    cargo geiger --output-format ascii --update-readme=false 2>/dev/null | tail -10 || true
    @echo "[4/6] cargo-vet (dependency audit trail)"
    cargo vet check || echo "WARNING: Unaudited dependencies found"
    @echo "[5/6] Dependency cycle check"
    ./scripts/check-cycles.sh
    @echo "[6/6] Module acyclicity"
    just arch-check || true
    @echo "=== Safety audit complete ==="

# === Testing ===
# Crate/feature groups are single-sourced in ci/test-matrix.toml
# (spec: ci-test-matrix) — the same definition CI runs.

# Run the default unit-test group (mirrors the CI "Unit Tests" gate)
test:
    python3 scripts/test_matrix.py --run default

# Run every host-compatible test group (skips incompatible ones loudly)
test-all:
    python3 scripts/test_matrix.py --run-all

# Hash 30 GiB for the eight largest NIST vectors, which are too slow for a
# debug build. All other vectors run in `just test`.
crypto-large-vectors:
    CARGO_PROFILE_RELEASE_OPT_LEVEL=3 ./scripts/run_one_test.sh crypto::kat::hashes::acvp_sha3_large_data --release -p smallaios-security --lib

# Check that the release code of ML-KEM and ML-DSA divides no secret value
crypto-division-check:
    python3 scripts/check_secret_division.py

# Compare the public-key code with libcrux, RustCrypto and dalek
crypto-oracles:
    {{cargo}} test --locked --manifest-path fuzz/oracles/Cargo.toml

# Print the stack that ML-KEM and ML-DSA need in release builds
crypto-stack-use:
    python3 scripts/crypto_stack_use.py

# Hybrid TLS handshake with the server of the Go library (GO=/path/to/go, 1.24+)
tls-interop:
    ./scripts/tls_interop.sh

# Check that the cryptographic test vectors are the converted ones
crypto-vectors-check:
    python3 -I tools/crypto-vectors/convert.py --verify security/testdata/crypto

# Run one named test group, e.g. `just test-group fs-features`
test-group group:
    python3 scripts/test_matrix.py --run {{group}}

# Our own GPU kernels for the Orin: build/gpu-kernels/ (needs ptxas 12.6.85).
# Never commit or pass on the images: see gpu-kernels/README.md
gpu-kernels *options:
    python3 scripts/build_gpu_kernels.py {{options}}

# Lint the GPU kernels and test their build. Needs no GPU, and no ptxas either
test-gpu-kernels:
    cd gpu-kernels && {{cargo}} fmt --check
    cd gpu-kernels && {{cargo}} clippy --locked --release --target nvptx64-nvidia-cuda -Zbuild-std=core -- -D warnings
    python3 scripts/test_build_gpu_kernels.py

# Run the GPU kernels on this PC's GPU (sm_86) and compare with the CPU
run-gpu-kernels *options:
    python3 scripts/run_gpu_kernels.py {{options}}

# List test groups, floors, and exclusions
test-matrix:
    python3 scripts/test_matrix.py --list

# Run Metal GPU tests (macOS only)
test-metal:
    {{cargo}} test -p smallaios-onnx-rt --features metal --lib -- metal_dispatch
    {{cargo}} test -p smallaios-arch-apple

# Run clippy lints (same crate/feature set as the CI "Clippy Lint" gate,
# derived from ci/test-matrix.toml)
clippy:
    {{cargo}} clippy $(python3 scripts/test_matrix.py --emit clippy-args) -- -D warnings

# Format all code
fmt:
    {{cargo}} fmt --all

# Check code formatting
fmt-check:
    {{cargo}} fmt --all -- --check

# === TLA+ Formal Verification ===

# Verify all TLA+ models with TLC, as the CI job does. The list of models
# is formal/models.toml. `just tla-verify --time-limit 0` runs without a
# time limit.
tla-verify *args:
    python3 scripts/tla_verify.py --jar "${TLA2TOOLS:-/usr/local/lib/tla2tools.jar}" {{args}}

# Verify SPIN/Promela models, as the CI job does. Models that are known to
# fail are listed in formal/known-failures.toml.
spin-verify *args:
    python3 scripts/spin_verify.py {{args}}

# === Supply Chain Security ===

# Run cargo-deny license/advisory checks
deny:
    cargo deny check --all-features

# Check for cyclic workspace dependencies
check-cycles:
    ./scripts/check-cycles.sh

# === Dependency Analysis ===

# Generate crate-level dependency graph (DOT + SVG)
depgraph:
    @mkdir -p build/analysis
    cargo depgraph --workspace-only --dedup-transitive-deps \
        | tee build/analysis/crate-deps.dot \
        | (dot -Tsvg -o build/analysis/crate-deps.svg 2>/dev/null \
            && echo "Generated build/analysis/crate-deps.svg" \
            || echo "WARNING: graphviz not installed, SVG skipped (DOT file saved)")
    @echo "DOT file: build/analysis/crate-deps.dot"

# Generate module-level dependency graphs (all crates or specific CRATE)
modgraph crate="":
    @mkdir -p build/analysis/modules
    {{ if crate != "" { "cargo modules dependencies --package " + crate + " --layout dot > build/analysis/modules/" + crate + ".dot && echo 'Generated build/analysis/modules/" + crate + ".dot'" } else { "for c in " + host_crates + "; do echo \"--- $c ---\"; cargo modules dependencies --package $c --layout dot > build/analysis/modules/$c.dot 2>/dev/null && echo \"  -> build/analysis/modules/$c.dot\" || echo \"  WARNING: $c module graph failed\"; done" } }}

# Check module-level acyclicity for all host crates.
# NOTE: cargo-modules' own `--acyclic` checks the raw item graph (every
# inherent method forms a trivial Type<->method cycle there), so we parse the
# filtered module-only DOT output and detect real cross-module cycles in
# scripts/module-cycles.py instead.
arch-check:
    @echo "Checking module-level acyclicity..."
    @command -v cargo-modules >/dev/null 2>&1 || { \
        echo "ERROR: cargo-modules not installed (cargo install cargo-modules --version 0.26.0 --locked)"; \
        exit 1; \
    }
    @fail=0; \
    for crate in {{host_crates}}; do \
        if ! out=$(cargo modules dependencies --package $crate --lib \
                --no-fns --no-types --no-traits --no-externs --no-sysroot \
                --layout dot 2>&1); then \
            echo "  $crate: ERROR running cargo-modules"; \
            printf '%s\n' "$out" | sed 's/^/    /' || true; \
            fail=1; \
        elif ! printf '%s\n' "$out" | python3 scripts/module-cycles.py $crate; then \
            fail=1; \
        fi; \
    done; \
    if [ "$fail" -eq 1 ]; then \
        echo "FAIL: module-level cycles (or cargo-modules errors) detected above"; \
        exit 1; \
    else \
        echo "All crates are acyclic at module level."; \
    fi

# Generate DSM adjacency matrix (JSON + CSV)
dsm:
    @mkdir -p build/analysis
    python3 scripts/dsm-matrix.py
    @echo "Generated build/analysis/dsm-matrix.json and dsm-matrix.csv"

# Run DSM analysis tool (propagation cost, fan-in/out, clusters, layering violations)
dsm-analyze: dsm
    @echo "Running DSM analysis..."
    @if [ -f tools/dsm/Cargo.toml ]; then \
        cargo run --manifest-path tools/dsm/Cargo.toml -- build/analysis/dsm-matrix.json build/analysis/dsm-metrics.json; \
        test -f build/analysis/dsm-metrics.json || { echo "ERROR: build/analysis/dsm-metrics.json was not produced"; exit 1; }; \
    else \
        echo "WARNING: tools/dsm/ crate not found, skipping DSM analysis"; \
    fi

# Run all dependency analysis (depgraph + modgraph + dsm + analysis)
arch: depgraph modgraph dsm dsm-analyze
    @echo "All dependency analysis complete. See build/analysis/"

# === Changelog ===

# Write the section of one version at the top of CHANGELOG.md (git-cliff).
# `since` is the newest commit that the release before already contained;
# leave it out to start after the newest version tag.
# v0.3.0 needs it, because v0.2.1 was squashed: `just changelog 0.3.0 bf16d47`
changelog version since="":
    #!/usr/bin/env bash
    set -euo pipefail
    if ! [[ "{{version}}" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]]; then
        echo "error: give the version without v, for example 0.3.0" >&2
        exit 1
    fi
    if grep -qF "## [{{version}}]" CHANGELOG.md; then
        echo "error: CHANGELOG.md already has a section for {{version}}" >&2
        exit 1
    fi
    if [ -n "{{since}}" ]; then
        git rev-parse --verify --quiet "{{since}}^{commit}" > /dev/null || {
            echo "error: no commit {{since}}" >&2
            exit 1
        }
        git-cliff --config cliff.toml --tag "v{{version}}" --prepend CHANGELOG.md -- "{{since}}..HEAD"
    else
        git-cliff --config cliff.toml --tag "v{{version}}" --unreleased --prepend CHANGELOG.md
    fi
    # git-cliff puts the new section directly under the header. Give every
    # version heading exactly one empty line above it.
    awk '/^## \[/ && last != "" { print "" } { print; last = $0 }' CHANGELOG.md | cat -s > CHANGELOG.md.new
    mv CHANGELOG.md.new CHANGELOG.md
    grep -n "^## \[" CHANGELOG.md

# === Release ===
# The whole order is in docs/release-runbook.md. These two only set the
# version: no tag, no push (release.toml).

# Show what `just release` would change
release-dry-run version:
    cargo release {{version}}

# Set the version in every crate and in Cargo.lock, and commit
release version:
    cargo release {{version}} --execute

# === Bare Metal Deploy ===

# Deploy kernel to TFTP server for network boot
deploy-netboot: build-kernel-arm
    sudo cp target/aarch64-unknown-none/release/smallaios-aarch64 \
        /srv/tftp/smallaios/smallaios-aarch64
    @echo "Deployed to TFTP. Reboot the board."

# Create full bootable RPi SD card
deploy-rpi-sdcard dev: build-kernel-arm
    sudo ./scripts/deploy-rpi-sdcard.sh full {{dev}} --skip-build

# Update kernel on RPi SD card (faster)
deploy-rpi-sdcard-update dev: build-kernel-arm
    sudo ./scripts/deploy-rpi-sdcard.sh update {{dev}} --skip-build

# Flash Jetson via USB recovery mode
deploy-jetson l4t: build-kernel-arm
    sudo ./scripts/deploy-jetson-flash.sh flash {{l4t}} --skip-build

# Connect to dev board serial console
serial dev="":
    ./scripts/serial-console.sh {{dev}}

# === Image Size Verification ===

# Check x86-64 kernel binary size
check-size-x86: build-kernel-x86
    #!/usr/bin/env bash
    set -euo pipefail
    size=$(stat --format=%s target/x86_64-unknown-none/release/smallaios-x86_64 2>/dev/null || \
        stat -f%z target/x86_64-unknown-none/release/smallaios-x86_64)
    max=$(({{max_kernel_size_mb}} * 1024 * 1024))
    echo "x86_64 kernel: $size bytes ($(( size / 1024 )) KB)"
    if [ "$size" -gt "$max" ]; then
        echo "FAIL: exceeds {{max_kernel_size_mb}} MB limit"; exit 1
    else
        echo "PASS: within {{max_kernel_size_mb}} MB limit"
    fi

# Check AArch64 kernel binary size
check-size-arm: build-kernel-arm
    #!/usr/bin/env bash
    set -euo pipefail
    size=$(stat --format=%s target/aarch64-unknown-none/release/smallaios-aarch64 2>/dev/null || \
        stat -f%z target/aarch64-unknown-none/release/smallaios-aarch64)
    max=$(({{max_kernel_size_mb}} * 1024 * 1024))
    echo "AArch64 kernel: $size bytes ($(( size / 1024 )) KB)"
    if [ "$size" -gt "$max" ]; then
        echo "FAIL: exceeds {{max_kernel_size_mb}} MB limit"; exit 1
    else
        echo "PASS: within {{max_kernel_size_mb}} MB limit"
    fi

# Check RISC-V kernel binary size
check-size-riscv: build-kernel-riscv
    #!/usr/bin/env bash
    set -euo pipefail
    size=$(stat --format=%s target/riscv64gc-unknown-none-elf/release/smallaios-riscv64 2>/dev/null || \
        stat -f%z target/riscv64gc-unknown-none-elf/release/smallaios-riscv64)
    max=$(({{max_kernel_size_mb}} * 1024 * 1024))
    echo "RISC-V kernel: $size bytes ($(( size / 1024 )) KB)"
    if [ "$size" -gt "$max" ]; then
        echo "FAIL: exceeds {{max_kernel_size_mb}} MB limit"; exit 1
    else
        echo "PASS: within {{max_kernel_size_mb}} MB limit"
    fi

# Check all kernel binary sizes
check-size: check-size-x86 check-size-arm check-size-riscv

# === Device Tree ===

# Compile Jetson device tree blob
dtb-jetson:
    dtc -I dts -O dtb -o arch/aarch64/dtb/tegra210-smallaios.dtb \
        arch/aarch64/dts/tegra210-smallaios.dts

# === Jetson Nano (Tegra X1) ===

# Build Jetson kernel image
build-kernel-jetson: dtb-jetson
    RUSTFLAGS="-D warnings -C link-arg=-Tarch/aarch64/linker-tegra.ld" \
    {{cargo}} build --release --target aarch64-unknown-none \
        -p smallaios-arch-aarch64 --no-default-features --features tegra-x1 \
        {{build_std}}
    $(which rust-objcopy 2>/dev/null || which llvm-objcopy 2>/dev/null || ls /usr/bin/llvm-objcopy-* 2>/dev/null | head -1 || echo llvm-objcopy) \
        -O binary \
        target/aarch64-unknown-none/release/smallaios-aarch64 \
        target/aarch64-unknown-none/release/Image

# Check Jetson kernel image size
check-size-jetson: build-kernel-jetson
    #!/usr/bin/env bash
    set -euo pipefail
    size=$(stat --format=%s target/aarch64-unknown-none/release/Image 2>/dev/null || \
        stat -f%z target/aarch64-unknown-none/release/Image)
    max=$(({{max_kernel_size_mb}} * 1024 * 1024))
    echo "Jetson Image: $size bytes ($(( size / 1024 )) KB)"
    if [ "$size" -gt "$max" ]; then
        echo "FAIL: exceeds {{max_kernel_size_mb}} MB limit"; exit 1
    else
        echo "PASS: within {{max_kernel_size_mb}} MB limit"
    fi

# Create Jetson SD card image
sdcard-jetson: build-kernel-jetson
    ./scripts/make-sdcard-jetson.sh

# === Roadmap ===

# Check openspec/roadmap.toml and print what a sync to GitHub would do
roadmap-check:
    python3 -I scripts/roadmap_sync.py

# Write the OpenSpec changes to the GitHub project (needs the gh scope "project")
roadmap-sync:
    python3 -I scripts/roadmap_sync.py --apply

# === Clean ===

# Remove all build artifacts
clean:
    {{cargo}} clean
