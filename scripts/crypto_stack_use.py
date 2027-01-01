#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Print the peak stack of the ML-KEM and ML-DSA operations in the release code.

    python3 scripts/crypto_stack_use.py            build and measure all targets
    python3 scripts/crypto_stack_use.py FILE.s     read assembly with .stack_sizes

The compiler states the frame size of each function (`-Z emit-stack-sizes`).
This script adds them up along the deepest chain of calls. Functions of other
crates, such as `memcpy`, are not in the file and count as 0. Link-time
optimisation of a final image can change the numbers.
"""

import glob
import os
import re
import subprocess
import sys

TARGETS = ["x86_64-unknown-none", "aarch64-unknown-none", "riscv64gc-unknown-none-elf"]
OPERATIONS = ["keygen", "encaps", "decaps", "sign", "verify"]
RETURN_ADDRESS = 8  # pushed by `call` on x86-64; small enough to count everywhere

LABEL = re.compile(r"^([A-Za-z_$][\w$.]*):")
SIZES = re.compile(r"^\s*\.section\s+\.stack_sizes,")
VALUE = re.compile(r"^\s*\.(byte|ascii)\s+(.*)")
SYMBOL = re.compile(r"[A-Za-z_$][\w$.]*")


def uleb128(data):
    return sum((byte & 0x7F) << (7 * i) for i, byte in enumerate(data))


def parse(text):
    """Frame size and named symbols per function."""
    sizes, named, label, reading, data = {}, {}, None, False, []
    for line in text.splitlines():
        match = LABEL.match(line)
        if match:
            label = match.group(1)
            sizes.setdefault(label, 0)
            named.setdefault(label, set())
        elif SIZES.match(line):
            reading, data = True, []
        elif reading:
            value = VALUE.match(line)
            if value and value.group(1) == "byte":
                data += [int(v, 0) for v in value.group(2).split(",")]
            elif value:
                data += [ord(c) for c in value.group(2).strip('"').encode().decode("unicode_escape")]
            elif line.lstrip().startswith(".section"):
                sizes[label] = uleb128(data)
                reading = False
        elif label and not line.lstrip().startswith("."):
            named[label].update(SYMBOL.findall(line.split("#")[0]))
    return sizes, named


def deepest(function, sizes, named, active=()):
    """The peak stack from `function` on, and the chain that needs it."""
    if function in active:
        sys.exit("recursion in " + function)
    best, chain = 0, []
    for callee in named[function]:
        if callee in sizes and callee != function:
            size, below = deepest(callee, sizes, named, active + (function,))
            if size > best:
                best, chain = size, below
    return sizes[function] + RETURN_ADDRESS + best, [(function, sizes[function])] + chain


def build(target):
    out = "target/crypto-stack"
    subprocess.run(
        ["cargo", "rustc", "--release", "--target", target, "-p", "smallaios-security", "--lib"]
        + ["--target-dir", out, "--", "--emit", "asm", "-Z", "emit-stack-sizes"],
        check=True,
        env=dict(os.environ, RUSTFLAGS="-D warnings"),
    )
    files = glob.glob("%s/%s/release/deps/smallaios_security-*.s" % (out, target))
    return max(files, key=os.path.getmtime)


def main(argv):
    for path in argv[1:] or [build(target) for target in TARGETS]:
        with open(path, encoding="utf-8") as f:
            sizes, named = parse(f.read())
        print(path)
        for function in sorted(sizes):
            match = re.search(r"\d\d(ml_(?:kem_768|dsa_65)_(\w+))$", function)
            if match and match.group(2) in OPERATIONS:
                size, chain = deepest(function, sizes, named)
                steps = " > ".join(
                    "%s %d" % (re.sub(r"^_R.*?crypto\d(?:ml_kem|ml_dsa|sha3)", "", n), s)
                    for n, s in chain
                )
                print("  %-18s %7d bytes  (%s)" % (match.group(1), size, steps))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
