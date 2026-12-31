#!/usr/bin/env bash
# SmallAIOS Boot-to-Inference Integration Test
# Task 13.2: QEMU boot-to-inference test harness
#
# Boots the SmallAIOS kernel in QEMU and monitors serial output for
# inference completion markers. Designed to be used in CI when QEMU
# is available.
#
# Usage:
#   ./scripts/qemu-boot-inference-test.sh [x86|arm|riscv]
#
# Only what the kernel prints itself counts: everything from the first
# line with "SmallAIOS" on. Firmware text before it, such as OpenSBI's
# "Boot HART", does not.
#   - any such line                           — kernel started
#   - "inference", "ONNX", "model", "tensor"  — inference pipeline reached
#   - "result", "output", "softmax", "prediction" in such a line
#                                             — inference completed
# "Boot complete" is no inference result. No kernel runs a model at boot
# today, so exit code 1 is the expected result.
#
# Exit codes:
#   0 — inference pipeline and its result detected
#   1 — boot detected but no inference
#   2 — no boot detected / the build tool is missing
# QEMU not installed: the test is skipped with exit code 0.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
ARCH="${1:-riscv}"
TIMEOUT="${TIMEOUT:-60}"
LOGFILE="${PROJECT_DIR}/boot-inference-test.log"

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
    echo "SKIP: $QEMU_BIN not found (install QEMU to run this test)"
    exit 0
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

# Check for inference markers
INFERENCE_DETECTED=false
if grep -qiE "inference|onnx|model|tensor" "$KERNEL_LOG"; then
    echo "PASS: Inference pipeline activity detected"
    INFERENCE_DETECTED=true
else
    echo "INFO: No inference pipeline markers found"
fi

# Check for completion markers
COMPLETION_DETECTED=false
if grep -qiE "result|output|softmax|prediction" "$KERNEL_LOG"; then
    echo "PASS: Inference result detected"
    COMPLETION_DETECTED=true
else
    echo "INFO: No inference result found"
fi

echo ""
echo "=== Test Result ==="
if $INFERENCE_DETECTED && $COMPLETION_DETECTED; then
    echo "PASS: Boot-to-inference cycle completed"
    exit 0
elif $BOOT_DETECTED; then
    echo "PARTIAL: The kernel boots, but it ran no inference"
    echo "NOTE: This is expected today: no kernel runs a model at boot."
    exit 1
else
    echo "FAIL: No boot output detected"
    echo "NOTE: The kernel may not have serial output configured for this arch."
    exit 2
fi
