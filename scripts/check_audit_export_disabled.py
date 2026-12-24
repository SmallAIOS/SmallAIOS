#!/usr/bin/env python3
"""Verify the feature-off container's dependency graph and linked symbols."""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import argparse
import pathlib
import re
import subprocess
import sys


def check_dependency_tree(tree):
    """Reject exporter dependencies or HTTP/2 enabled in production edges."""
    saw_container = False
    saw_net = False
    for line in tree.splitlines():
        if not line.strip():
            continue
        package, separator, features = line.partition("|")
        if not separator or not package.split():
            raise ValueError("unexpected cargo tree output")
        name = package.split()[0]
        enabled = features.removesuffix(" (*)").strip().split(",")
        if name == "smallaios-container":
            saw_container = True
            if "audit-export" in enabled:
                raise ValueError("container audit-export feature is enabled")
        if name == "smallaios-audit-export":
            raise ValueError("exporter crate remains in the production dependency graph")
        if name == "smallaios-net":
            saw_net = True
            if "http2" in enabled:
                raise ValueError("HTTP/2 remains enabled on smallaios-net")
    if not saw_container or not saw_net:
        raise ValueError("dependency evidence lacks container or network crate")


def check_symbols(symbols):
    """Recognize both mangled and demangled Rust symbol names."""
    if not symbols.strip():
        raise ValueError("symbol evidence is empty")
    if not re.search(r"smallaios_container.*main", symbols):
        raise ValueError("unstripped container main symbol is missing")
    prohibited = re.search(
        r"smallaios_audit_export|audit_export_runtime|smallaios_net[^\n]*http2",
        symbols,
    )
    if prohibited:
        raise ValueError("exporter or HTTP/2 code remains linked: " + prohibited.group())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=pathlib.Path, required=True)
    args = parser.parse_args()
    root = pathlib.Path(__file__).resolve().parents[1]
    try:
        tree = subprocess.run(
            ["cargo", "tree", "--locked", "-p", "smallaios-container",
             "--no-default-features", "--edges", "normal,build", "--prefix", "none",
             "--format", "{p}|{f}"],
            cwd=root, check=True, capture_output=True, text=True,
        ).stdout
        check_dependency_tree(tree)
        symbols = subprocess.run(
            ["nm", str(args.binary.resolve())],
            check=True, capture_output=True, text=True,
        ).stdout
        check_symbols(symbols)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        print(f"audit-export feature-off check failed: {error}", file=sys.stderr)
        return 1
    print("audit-export feature-off check passed: no exporter dependency, HTTP/2 feature, or linked exporter code")
    return 0


if __name__ == "__main__":
    sys.exit(main())
