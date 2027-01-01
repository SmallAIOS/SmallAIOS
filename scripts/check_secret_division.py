#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Fail if the release code of ML-KEM or ML-DSA has a division instruction.

    python3 scripts/check_secret_division.py            build and check all
    python3 scripts/check_secret_division.py FILE.s     check assembly files

The time of a division depends on its operands, so a division of a secret value
can leak it (KyberSlash). A script cannot tell a secret operand from a public
one. It therefore refuses every division in these functions, except in those
that `ALLOWED` names with a reason.

Limits: it reads the code of the `security` crate as the release profile
compiles it. Link-time optimisation of a final image can still change it. The
Keccak permutation in `sha3.rs` divides loop indices and is not checked.
"""

import glob
import os
import re
import subprocess
import sys

TARGETS = ["x86_64-unknown-none", "aarch64-unknown-none", "riscv64gc-unknown-none-elf"]

# Part of a function name -> why its divisions are of public data.
#
# `use_hint_coeff` of ML-DSA divides public data in the source. The compiler
# makes shifts of it today. Add it here if that changes.
ALLOWED = {}

# Without these functions in the file, the check would look at the wrong code.
EXPECTED = [
    ("ml_kem", "ml_kem_768_keygen"),
    ("ml_kem", "ml_kem_768_encaps"),
    ("ml_kem", "ml_kem_768_decaps"),
    ("ml_dsa", "ml_dsa_65_keygen"),
    ("ml_dsa", "ml_dsa_65_sign"),
    ("ml_dsa", "ml_dsa_65_verify"),
]

LABEL = re.compile(r"^([A-Za-z_$][\w$.]*):")
DIVISION = re.compile(
    r"^\s+(?:"
    r"(?:lock\s+)?i?div[bwlq]?"  # x86-64
    r"|[us]div"  # AArch64
    r"|(?:div|rem)u?w?"  # RISC-V
    r")\s"
)
OUTLINED = re.compile(r"\bOUTLINED_FUNCTION_\d+\b")
HELPER = re.compile(r"\b__(?:aeabi_)?u?(?:div|mod|divmod)[sdt]i[34]\b")


def covered(label):
    """The module and name for a function that the check covers, or None."""
    match = re.search(r"\d+(ml_kem|ml_dsa)(.*)", label)
    return (match.group(1), match.group(2)) if match else None


def check(text):
    """The errors in one assembly file."""
    # Per function: its divisions and the shared pieces that it jumps to. LLVM
    # moves repeated code into `OUTLINED_FUNCTION_n` on AArch64.
    divisions, pieces, label = {}, {}, None
    for number, line in enumerate(text.splitlines(), 1):
        match = LABEL.match(line)
        if match:
            label = match.group(1)
            divisions[label], pieces[label] = [], set()
        elif label and not line.lstrip().startswith("."):
            if DIVISION.match(line) or HELPER.search(line):
                divisions[label].append("line %d: `%s`" % (number, " ".join(line.split())))
            pieces[label].update(OUTLINED.findall(line))

    errors, seen = [], []
    for label in divisions:
        function = covered(label)
        if not function:
            continue
        seen.append(function)
        if any(name in function[1] for name in ALLOWED):
            continue
        reached, todo = set(), [label]
        while todo:
            current = todo.pop()
            if current not in reached and current in divisions:
                reached.add(current)
                todo.extend(pieces[current])
        for current in sorted(reached):
            for division in divisions[current]:
                errors.append("%s in %s %s" % (division, function[0], function[1]))
    for module, name in EXPECTED:
        if not any(module == m and name in n for m, n in seen):
            errors.append("%s not found: this file does not show the code to check" % name)
    return errors


def build(target):
    out = "target/secret-division"
    env = dict(os.environ, RUSTFLAGS="-D warnings")
    subprocess.run(
        ["cargo", "rustc", "--release", "--target", target, "-p", "smallaios-security"]
        + ["--lib", "--target-dir", out, "--", "--emit", "asm"],
        check=True,
        env=env,
    )
    files = glob.glob("%s/%s/release/deps/smallaios_security-*.s" % (out, target))
    return max(files, key=os.path.getmtime)


def main(argv):
    failed = False
    for path in argv[1:] or [build(target) for target in TARGETS]:
        with open(path, encoding="utf-8") as f:
            errors = check(f.read())
        print("%s: %s" % (path, "FAIL" if errors else "no division in ML-KEM and ML-DSA"))
        for error in errors:
            print("  " + error)
        failed |= bool(errors)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
