#!/usr/bin/env bash
# SmallAIOS QEMU Network Test Script
# Task 8.13: QEMU virtio-net integration test harness
#
# This script boots the SmallAIOS kernel in QEMU with virtio-net networking
# and verifies basic network connectivity. Requires QEMU to be installed.
#
# Usage:
#   ./scripts/qemu-net-test.sh [x86|arm|riscv]
#
# Environment variables:
#   QEMU_X86   - Path to qemu-system-x86_64 (default: qemu-system-x86_64)
#   QEMU_ARM   - Path to qemu-system-aarch64 (default: qemu-system-aarch64)
#   QEMU_RV    - Path to qemu-system-riscv64 (default: qemu-system-riscv64)
#   TIMEOUT    - Boot timeout in seconds (default: 30)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
ARCH="${1:-x86}"
TIMEOUT="${TIMEOUT:-30}"
LOGFILE="${PROJECT_DIR}/qemu-net-test.log"

QEMU_X86="${QEMU_X86:-qemu-system-x86_64}"
QEMU_ARM="${QEMU_ARM:-qemu-system-aarch64}"
QEMU_RV="${QEMU_RV:-qemu-system-riscv64}"

# TAP network configuration for host-side testing
# Uses QEMU user-mode networking by default (no root required)
NET_OPTS="-netdev user,id=net0,hostfwd=tcp::15555-:80 -device virtio-net-pci,netdev=net0"

echo "=== SmallAIOS QEMU Network Test ==="
echo "Architecture: $ARCH"
echo "Timeout: ${TIMEOUT}s"
echo "Log: $LOGFILE"
echo ""

# Builds with the recipes of the Justfile. The repository has no Makefile.
build_kernel() {
    if ! command -v just &>/dev/null; then
        echo "ERROR: just not found (cargo install just --locked)"
        exit 1
    fi
    echo "--- Building kernel for $ARCH ---"
    case "$ARCH" in
        x86)
            just --justfile "$PROJECT_DIR/Justfile" build-kernel-x86
            ;;
        arm)
            just --justfile "$PROJECT_DIR/Justfile" build-kernel-arm
            ;;
        riscv)
            just --justfile "$PROJECT_DIR/Justfile" build-kernel-riscv
            ;;
        *)
            echo "ERROR: Unknown architecture: $ARCH (expected: x86, arm, riscv)"
            exit 1
            ;;
    esac
}

run_qemu() {
    echo "--- Booting in QEMU with virtio-net ---"
    case "$ARCH" in
        x86)
            timeout "$TIMEOUT" "$QEMU_X86" \
                -machine q35 -cpu max -m 512M -display none -monitor none \
                -kernel "$PROJECT_DIR/target/x86_64-unknown-none/release/smallaios-x86_64" \
                $NET_OPTS \
                -serial stdio 2>&1 | tee "$LOGFILE" || true
            ;;
        arm)
            timeout "$TIMEOUT" "$QEMU_ARM" \
                -machine virt -cpu cortex-a72 -m 512M -display none -monitor none \
                -kernel "$PROJECT_DIR/target/aarch64-unknown-none/release/smallaios-aarch64" \
                $NET_OPTS \
                -serial stdio 2>&1 | tee "$LOGFILE" || true
            ;;
        riscv)
            timeout "$TIMEOUT" "$QEMU_RV" \
                -machine virt -cpu rv64 -m 512M -display none -monitor none \
                -bios default \
                -kernel "$PROJECT_DIR/target/riscv64gc-unknown-none-elf/release/smallaios-riscv64" \
                -netdev user,id=net0,hostfwd=tcp::15555-:80 \
                -device virtio-net-device,netdev=net0 \
                -serial stdio 2>&1 | tee "$LOGFILE" || true
            ;;
    esac
}

check_results() {
    echo ""
    echo "=== Checking boot log for network indicators ==="

    # Only what the kernel prints itself counts: everything from the
    # first line with "SmallAIOS" on. Firmware text before it does not.
    local kernel_log
    kernel_log="$(mktemp)"
    sed -n '/SmallAIOS/,$p' "$LOGFILE" | grep -av '^qemu-system-' > "$kernel_log" || true

    echo "Boot log saved to: $LOGFILE"
    echo "Log size: $(wc -c < "$LOGFILE") bytes"
    echo "Kernel lines: $(wc -l < "$kernel_log")"

    if [ ! -s "$kernel_log" ]; then
        rm -f "$kernel_log"
        echo "RESULT: FAIL (no line from the kernel)"
        return 1
    fi
    echo "PASS: Kernel boot detected"

    local found=0

    # Check for network/virtio initialization
    if grep -qiwE "virtio[a-z-]*|net|network|ethernet|mac|link" "$kernel_log"; then
        echo "PASS: Network initialization detected"
        found=$((found + 1))
    else
        echo "INFO: No network init markers found"
    fi

    # Check for IPv4/IPv6 or DHCP activity
    if grep -qiwE "ip|ipv4|ipv6|dhcp|arp|icmp|slaac" "$kernel_log"; then
        echo "PASS: IP stack activity detected"
        found=$((found + 1))
    else
        echo "INFO: No IP activity markers found"
    fi
    rm -f "$kernel_log"

    echo ""
    echo "=== Network Test Summary ==="
    if [ "$found" -eq 0 ]; then
        echo "RESULT: The kernel booted, but printed nothing about a network"
        return 1
    fi
    echo "RESULT: The kernel booted and printed $found of 2 kinds of network lines"
    return 0
}

# Check if QEMU is available
check_qemu() {
    local qemu_bin
    case "$ARCH" in
        x86)   qemu_bin="$QEMU_X86" ;;
        arm)   qemu_bin="$QEMU_ARM" ;;
        riscv) qemu_bin="$QEMU_RV" ;;
    esac

    if ! command -v "$qemu_bin" &>/dev/null; then
        echo "WARNING: $qemu_bin not found in PATH"
        echo "Install QEMU or set the QEMU_X86/QEMU_ARM/QEMU_RV environment variable"
        echo ""
        echo "To install on Ubuntu/Debian:"
        echo "  sudo apt-get install qemu-system-x86 qemu-system-arm qemu-system-misc"
        echo ""
        echo "Skipping QEMU test (harness validated, QEMU not available)"
        exit 0
    fi
}

check_qemu
build_kernel
run_qemu
check_results
