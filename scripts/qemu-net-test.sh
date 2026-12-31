#!/usr/bin/env bash
# SmallAIOS QEMU Network Test Script
# Task 8.13: QEMU virtio-net integration test harness
#
# This script boots the SmallAIOS kernel in QEMU with a virtio-net device
# and shows what the kernel prints about a network. It cannot pass today:
# no kernel links the network stack (`smallaios-net` is no dependency of an
# `arch/` crate), so no kernel prints a line that proves a link or an
# address. Words like "net", "link" or "ip" somewhere in the log prove
# nothing, so the script never reports a pass because of them. When a
# kernel prints such a line, put it into `check_results` as the one exact
# line that passes. No CI job calls this script.
#
# Usage:
#   ./scripts/qemu-net-test.sh [x86|arm|riscv]
#
# Exit codes:
#   1 — always, when the kernel ran: the network is not proven
#   2 — QEMU or the build tool is missing, or the kernel printed nothing
#
# Environment variables:
#   QEMU_X86   - Path to qemu-system-x86_64 (default: qemu-system-x86_64)
#   QEMU_ARM   - Path to qemu-system-aarch64 (default: qemu-system-aarch64)
#   QEMU_RV    - Path to qemu-system-riscv64 (default: qemu-system-riscv64)
#   TIMEOUT    - Boot timeout in seconds (default: 30)
#   LOGFILE    - Where the serial output goes (default: target/qemu-net-test.log)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
ARCH="${1:-x86}"
TIMEOUT="${TIMEOUT:-30}"
LOGFILE="${LOGFILE:-$PROJECT_DIR/target/qemu-net-test.log}"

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
        exit 2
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
            exit 2
            ;;
    esac
}

run_qemu() {
    echo "--- Booting in QEMU with virtio-net ---"
    mkdir -p "$(dirname "$LOGFILE")"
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
        return 2
    fi
    echo "INFO: Kernel boot detected"

    # For the reader only. These words do not prove a network: "no network
    # link" contains two of them.
    echo "Kernel lines that mention a network (for the reader, not judged):"
    grep -aiwE "virtio[a-z-]*|net|network|ethernet|mac|link|ip|ipv4|ipv6|dhcp|arp|icmp|slaac" \
        "$kernel_log" | sed 's/^/    /' || echo "    none"
    rm -f "$kernel_log"

    echo ""
    echo "=== Network Test Summary ==="
    echo "RESULT: NOT PROVEN. The kernel booted. No kernel prints a line that"
    echo "        proves a network link or an address, so this script cannot pass yet."
    return 1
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
        echo "NOT RUN: without QEMU nothing was tested"
        exit 2
    fi
}

check_qemu
build_kernel
run_qemu
check_results
