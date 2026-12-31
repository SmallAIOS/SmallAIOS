#!/usr/bin/env bash
# SmallAIOS Boot-to-Inference Integration Test
# Task 13.2: QEMU boot-to-inference test harness
#
# Boots the SmallAIOS kernel in QEMU and looks in its serial output for
# the one line that a kernel prints after an inference has run. No CI job
# calls this script.
#
# Usage:
#   ./scripts/qemu-boot-inference-test.sh [x86|arm|riscv]
#
# Only what the kernel prints itself counts: everything from the first
# line with "SmallAIOS" on. Firmware text before it, such as OpenSBI's
# "Boot HART", does not.
#   - any such line                       — kernel started
#   - the exact line "[onnx] CPU inference OK"
#                                         — an inference ran and gave a result
# That line comes from `arch/aarch64/src/onnx_demo.rs`, after MatMul, ReLU
# and Softmax ran on fixed numbers. Words like "inference", "model" or
# "output" somewhere in the log prove nothing and are not looked for, and
# "Boot complete" is no inference result.
#
# None of the three kernels that this script builds runs an inference at
# boot, so exit code 1 is the expected result today. Two other builds do:
# the Jetson Nano build (feature `tegra-x1`) prints the line above, and the
# Orin NX build with feature `llm` answers a prompt
# (docs/benchmarks/granite-orin-bare-metal.md). This script builds neither.
#
# Exit codes:
#   0 — the kernel printed "[onnx] CPU inference OK"
#   1 — the kernel booted and did not print that line
#   2 — no boot detected, or QEMU or the build tool is missing
#
# Environment variables:
#   QEMU_X86, QEMU_ARM, QEMU_RV — the emulator to call
#   TIMEOUT — seconds to let the kernel run (default: 60)
#   LOGFILE — where the serial output goes
#             (default: target/boot-inference-test.log)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
ARCH="${1:-riscv}"
TIMEOUT="${TIMEOUT:-60}"
LOGFILE="${LOGFILE:-$PROJECT_DIR/target/boot-inference-test.log}"

# The one line that counts as an inference result.
INFERENCE_DONE_LINE="[onnx] CPU inference OK"

QEMU_X86="${QEMU_X86:-qemu-system-x86_64}"
QEMU_ARM="${QEMU_ARM:-qemu-system-aarch64}"
QEMU_RV="${QEMU_RV:-qemu-system-riscv64}"

echo "=== SmallAIOS Boot-to-Inference Test ==="
echo "Architecture: $ARCH"
echo "Timeout: ${TIMEOUT}s"
echo ""

# Check QEMU availability
get_qemu_bin() {
    case "$ARCH" in
        x86)   echo "$QEMU_X86" ;;
        arm)   echo "$QEMU_ARM" ;;
        riscv) echo "$QEMU_RV" ;;
        *)     echo ""; return 1 ;;
    esac
}

QEMU_BIN="$(get_qemu_bin)"
if ! command -v "$QEMU_BIN" &>/dev/null; then
    echo "NOT RUN: $QEMU_BIN not found (install QEMU to run this test)"
    exit 2
fi

# Build the kernel with the recipes of the Justfile. The repository has no
# Makefile.
if ! command -v just &>/dev/null; then
    echo "FAIL: just not found (cargo install just --locked)"
    exit 2
fi
echo "--- Building kernel ---"
case "$ARCH" in
    x86)   just --justfile "$PROJECT_DIR/Justfile" build-kernel-x86 ;;
    arm)   just --justfile "$PROJECT_DIR/Justfile" build-kernel-arm ;;
    riscv) just --justfile "$PROJECT_DIR/Justfile" build-kernel-riscv ;;
esac

# Boot in QEMU and capture output
mkdir -p "$(dirname "$LOGFILE")"
echo "--- Booting in QEMU (timeout ${TIMEOUT}s) ---"
case "$ARCH" in
    x86)
        timeout "$TIMEOUT" "$QEMU_BIN" \
            -machine q35 -cpu max -m 512M -display none -monitor none \
            -kernel "$PROJECT_DIR/target/x86_64-unknown-none/release/smallaios-x86_64" \
            -serial stdio 2>&1 | tee "$LOGFILE" || true
        ;;
    arm)
        timeout "$TIMEOUT" "$QEMU_BIN" \
            -machine virt -cpu cortex-a72 -m 512M -display none -monitor none \
            -kernel "$PROJECT_DIR/target/aarch64-unknown-none/release/smallaios-aarch64" \
            -serial stdio 2>&1 | tee "$LOGFILE" || true
        ;;
    riscv)
        timeout "$TIMEOUT" "$QEMU_BIN" \
            -machine virt -cpu rv64 -m 512M -display none -monitor none \
            -bios default \
            -kernel "$PROJECT_DIR/target/riscv64gc-unknown-none-elf/release/smallaios-riscv64" \
            -serial stdio 2>&1 | tee "$LOGFILE" || true
        ;;
esac

echo ""
echo "=== Analyzing boot log ==="
echo "Log size: $(wc -c < "$LOGFILE") bytes"

# Only the kernel's own lines count.
KERNEL_LOG="$(mktemp)"
trap 'rm -f "$KERNEL_LOG"' EXIT
sed -n '/SmallAIOS/,$p' "$LOGFILE" | grep -av '^qemu-system-' > "$KERNEL_LOG" || true
echo "Kernel lines: $(wc -l < "$KERNEL_LOG")"

# Check for boot markers
BOOT_DETECTED=false
if [ -s "$KERNEL_LOG" ]; then
    echo "PASS: Kernel boot detected"
    BOOT_DETECTED=true
else
    echo "FAIL: No line from the kernel found"
fi

# Check for the line that a kernel prints after an inference. The whole
# line must match; a carriage return at its end is allowed.
INFERENCE_DETECTED=false
if tr -d '\r' < "$KERNEL_LOG" | grep -qxF -e "$INFERENCE_DONE_LINE"; then
    echo "PASS: The kernel printed \"$INFERENCE_DONE_LINE\""
    INFERENCE_DETECTED=true
else
    echo "INFO: The kernel did not print \"$INFERENCE_DONE_LINE\""
fi

echo ""
echo "=== Test Result ==="
if $INFERENCE_DETECTED; then
    echo "PASS: The kernel booted and ran an inference"
    exit 0
elif $BOOT_DETECTED; then
    echo "PARTIAL: The kernel boots, but it ran no inference"
    echo "NOTE: This is expected today: none of the three kernels that this"
    echo "      script builds runs an inference at boot."
    exit 1
else
    echo "FAIL: No boot output detected"
    echo "NOTE: The kernel may not have serial output configured for this arch."
    exit 2
fi
