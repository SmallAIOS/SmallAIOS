#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Check the numbers, lists and picture link in the documents against the source.

    check_docs_counts.py           report every difference; exit 1 if there is one
    check_docs_counts.py --fix     rewrite wrong numbers and the picture link
    check_docs_counts.py --list    print the counts and how each one is made

A number in a document is checked when it stands between two markers, which
do not show on the rendered page:

    <!--count:tla-models-->23<!--/count-->

Markers are read in README.md, CLAUDE.md, formal/README.md and docs/**/*.md.
Markers in a code block would show as text there, so do not put them in one.

A .rst file cannot hide a marker inside a line. There a number is a named
substitution, defined once in the file and used in the text as |count-syscalls|:

    .. |count-syscalls| replace:: 73

Two more things are checked in README.md: the crate table names every
workspace member, and the list under "Formal Verification" names every TLA+
model that CI runs. --fix does not write these, because each new entry needs a
description from a person.

The architecture picture in README.md is a link that contains the whole
diagram source in compressed form. It must decode to docs/architecture.puml.

Standard library only, Python >= 3.9, no cargo and no network access.
"""

import argparse
import base64
import binascii
import os
import re
import sys
import tomllib
import zlib

from test_matrix import load_matrix

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

README = "README.md"
DIAGRAM = "docs/architecture.puml"
CI_WORKFLOW = ".github/workflows/ci.yml"
FORMAL_MODELS = "formal/models.toml"
OPERATORS = "onnx-rt/src/operators.rs"
SYSCALLS = "kernel/src/syscall/mod.rs"

COUNT_RE = re.compile(r"<!--count:([^>]*?)-->(.*?)<!--/count-->", re.DOTALL)
RST_COUNT_RE = re.compile(r"^(\.\. \|count-([^|\n]+)\| replace::)[ \t]*(.*)$", re.MULTILINE)
LINK_RE = re.compile(r"https://kroki\.io/plantuml/svg/([A-Za-z0-9_=-]+)")
# The kroki.io server refuses a longer address (default of its setting
# KROKI_MAX_URI_LENGTH).
MAX_LINK = 4096


class CheckError(Exception):
    """The source no longer has the shape this script reads."""


def read(root, path):
    try:
        with open(os.path.join(root, path), encoding="utf-8") as fh:
            return fh.read()
    except OSError as err:
        raise CheckError(f"cannot read {path}: {err.strerror}") from err


def section(text, start, end, path):
    """Return the text between two literal strings, or fail."""
    before, found, rest = text.partition(start)
    body, closed, _ = rest.partition(end)
    if not found or not closed:
        raise CheckError(f"{path}: no block from {start!r} to {end!r}")
    return body


def unique(names, what):
    if not names:
        raise CheckError(f"found no {what}")
    if len(names) != len(set(names)):
        raise CheckError(f"the same name occurs twice in {what}")
    return names


# ---------------------------------------------------------------------------
# What the source says
# ---------------------------------------------------------------------------

def workspace_members(root):
    """Paths under `members` in the root Cargo.toml."""
    body = section(read(root, "Cargo.toml"), "\nmembers = [", "\n]", "Cargo.toml")
    body = re.sub(r"#.*", "", body)
    return unique(re.findall(r'"([^"]+)"', body), "workspace members")


def is_tool(member):
    """Developer tools are never part of a container or a kernel."""
    return member == "xtask" or member.startswith("tools/")


def package_name(root, member):
    path = f"{member}/Cargo.toml"
    match = re.search(r'^name\s*=\s*"([^"]+)"', read(root, path), re.MULTILINE)
    if not match:
        raise CheckError(f"{path}: no package name")
    return match.group(1)


def onnx_operators(root):
    """Operator names the runtime looks up before it dispatches a node."""
    text = read(root, OPERATORS)
    body = section(text, "pub fn parse_str(name: &str) -> Option<Self> {",
                   "_ => None", OPERATORS)
    names = unique(re.findall(r'^\s*"(\w+)"\s*=>\s*Some\(OpKind::\w+\)', body,
                              re.MULTILINE), "ONNX operators")
    inventory = section(text, "pub const SUPPORTED_OPS_INVENTORY", "\n];", OPERATORS)
    listed = re.findall(r'"(\w+)",\s*OperatorStatus::Implemented\b', inventory)
    if set(names) != set(listed):
        raise CheckError(f"{OPERATORS}: lookup and inventory differ: "
                         f"{sorted(set(names) ^ set(listed))}")
    return names


def syscall_numbers(root):
    """Syscall numbers that have a handler in the dispatch table."""
    text = read(root, SYSCALLS)
    body = section(text, "pub mod nr {", "\n}", SYSCALLS)
    names = unique(re.findall(r"^\s*pub const (\w+): usize", body, re.MULTILINE),
                   "syscall numbers")
    routed = re.findall(r"^\s*table\[nr::(\w+)\]\s*=", text, re.MULTILINE)
    if set(names) != set(routed):
        raise CheckError(f"{SYSCALLS}: numbers and dispatch table differ: "
                         f"{sorted(set(names) ^ set(routed))}")
    return names


def formal_lists(root):
    """The lists of formal models that CI and the `just` recipes run."""
    try:
        return tomllib.loads(read(root, FORMAL_MODELS))
    except tomllib.TOMLDecodeError as err:
        raise CheckError(f"{FORMAL_MODELS}: {err}") from err


def tla_models(root):
    """Models that scripts/tla_verify.py runs in the CI job `tla-verify`."""
    try:
        listed = formal_lists(root)["tla"]["models"]
    except (KeyError, TypeError):
        raise CheckError(f"{FORMAL_MODELS}: no list tla.models") from None
    names = unique(listed, "TLA+ models")
    for name in names:
        for suffix in ("tla", "cfg"):
            if not os.path.isfile(os.path.join(root, "formal/tla", f"{name}.{suffix}")):
                raise CheckError(f"CI runs {name}, but formal/tla/{name}.{suffix} is missing")
    return names


def spin_models(root):
    """Files that scripts/spin_verify.py runs in the CI job `spin-verify`."""
    try:
        folders = formal_lists(root)["spin"]["folders"]
    except (KeyError, TypeError):
        raise CheckError(f"{FORMAL_MODELS}: no list spin.folders") from None
    found = []
    for folder in folders:
        try:
            names = os.listdir(os.path.join(root, folder))
        except OSError as err:
            raise CheckError(f"cannot read {folder}: {err.strerror}") from err
        found += [f"{folder}/{name}" for name in names if name.endswith(".pml")]
    return unique(found, "SPIN models")


def default_test_group(root):
    groups, _ = load_matrix(os.path.join(root, "ci", "test-matrix.toml"))
    try:
        return groups["default"]
    except KeyError:
        raise CheckError("ci/test-matrix.toml: no group named default") from None


def coverage_floor(root):
    job = section(read(root, CI_WORKFLOW), "\n  coverage-threshold:", "\n  change-gates:",
                  CI_WORKFLOW)
    match = re.search(r"--fail-under-lines (\d+)", job)
    if not match:
        raise CheckError(f"{CI_WORKFLOW}: no --fail-under-lines")
    return int(match.group(1))


def derive_counts(root):
    """Return {name: (value, counting rule)}."""
    members = workspace_members(root)
    tools = [m for m in members if is_tool(m)]
    group = default_test_group(root)
    return {
        "workspace-members": (len(members), "entries of `members` in Cargo.toml"),
        "product-crates": (len(members) - len(tools),
                           "workspace members that are not developer tools"),
        "tool-crates": (len(tools), "workspace members `xtask` and `tools/*`"),
        "onnx-operators": (len(onnx_operators(root)),
                           f"operator names in OpKind::parse_str, {OPERATORS}"),
        "syscalls": (len(syscall_numbers(root)),
                     f"numbers in the dispatch table of {SYSCALLS}; includes handlers "
                     "that only return 'not supported'"),
        "tla-models": (len(tla_models(root)), "models the CI job tla-verify runs"),
        "spin-models": (len(spin_models(root)), "models the CI job spin-verify runs"),
        "test-crates": (len(group["crates"]),
                        "crates in the group `default` of ci/test-matrix.toml"),
        "test-floor": (group["min_tests"],
                       "fewest tests that group must run, or CI fails"),
        "coverage-floor": (coverage_floor(root), "percent, --fail-under-lines of the CI job coverage-threshold"),
    }


# ---------------------------------------------------------------------------
# What the documents say
# ---------------------------------------------------------------------------

def documents(root):
    found = [README, "CLAUDE.md", "formal/README.md"]
    for folder, subfolders, names in os.walk(os.path.join(root, "docs")):
        subfolders[:] = sorted(d for d in subfolders if not d.startswith("_"))
        found += [os.path.relpath(os.path.join(folder, name), root)
                  for name in sorted(names) if name.endswith((".md", ".rst"))]
    return found


def check_counts(path, text, counts):
    """Return (problems that --fix repairs, other problems, repaired text)."""
    fixable, other = [], []

    def replace(match):
        name, shown = match.groups()
        line = text.count("\n", 0, match.start()) + 1
        if name not in counts:
            other.append(f"{path}:{line}: unknown count {name!r}")
            return match.group(0)
        wanted = f"{counts[name][0]:,}"
        if shown != wanted:
            fixable.append(f"{path}:{line}: {name} is {wanted}, the text says {shown!r}")
        return f"<!--count:{name}-->{wanted}<!--/count-->"

    fixed = COUNT_RE.sub(replace, text)
    if (text.count("<!--count:") != len(COUNT_RE.findall(text))
            or text.count("<!--/count-->") != len(COUNT_RE.findall(text))
            or any("<!--" in shown for _, shown in COUNT_RE.findall(text))):
        # Never rewrite a file whose markers do not pair up: text between two
        # numbers could be lost.
        return [], [f"{path}: a count marker is not opened or not closed"], text
    return fixable, other, fixed


def check_rst_counts(path, text, counts):
    """Same result as check_counts, for the substitutions in a .rst file."""
    fixable, other = [], []

    def replace(match):
        start, name, shown = match.groups()
        line = text.count("\n", 0, match.start()) + 1
        if name not in counts:
            other.append(f"{path}:{line}: unknown count {name!r}")
            return match.group(0)
        wanted = f"{counts[name][0]:,}"
        if shown != wanted:
            fixable.append(f"{path}:{line}: {name} is {wanted}, the text says {shown!r}")
        return f"{start} {wanted}"

    fixed = RST_COUNT_RE.sub(replace, text)
    defined = {name for _, name, _ in RST_COUNT_RE.findall(text)}
    used = re.findall(r"(?<!\.\. )\|count-([^|\n]+)\|", text)
    other += [f"{path}: |count-{name}| is used but not defined"
              for name in sorted(set(used) - defined)]
    return fixable, other, fixed


def encode_diagram(source):
    packed = zlib.compress(source.encode("utf-8"), 9)
    return base64.urlsafe_b64encode(packed).decode("ascii")


def decode_diagram(code):
    try:
        packed = base64.b64decode(code, altchars=b"-_", validate=True)
        return zlib.decompress(packed).decode("utf-8")
    except (binascii.Error, zlib.error, UnicodeDecodeError):
        return None


def check_link(text, source):
    """Same result as check_counts, for the picture link in README.md."""
    links = LINK_RE.findall(text)
    if len(links) != 1:
        return [], [f"{README}: expected one kroki.io picture link, found {len(links)}"], text
    if decode_diagram(links[0]) == source:
        return [], [], text
    link = "https://kroki.io/plantuml/svg/" + encode_diagram(source)
    if len(link) > MAX_LINK:
        return [], [f"{README}: the picture link would have {len(link)} characters, "
                    f"kroki.io accepts {MAX_LINK}; make {DIAGRAM} smaller"], text
    return ([f"{README}: the picture link does not decode to {DIAGRAM}"], [],
            LINK_RE.sub(lambda _: link, text))


def compare_names(what, shown, wanted):
    problems = [f"{README}: {what}: {name} is missing" for name in wanted if name not in shown]
    problems += [f"{README}: {what}: {name} is not in the source"
                 for name in shown if name not in wanted]
    problems += [f"{README}: {what}: {name} is listed twice"
                 for name in sorted(set(shown)) if shown.count(name) > 1]
    return problems


def check_lists(root, text):
    # The closing "\n## " is looked up in text that always has one.
    text += "\n## "
    table = section(text, "\n## Workspace Crates\n", "\n## ", README)
    crates = re.findall(r"^\|\s*`([^`]+)`", table, re.MULTILINE)
    proof = section(text, "\n## Formal Verification\n", "\n## ", README)
    models = []
    for line in re.findall(r"^- \*\*[^*]+\*\*: (.+)$", proof, re.MULTILINE):
        models += [name.strip() for name in line.split(",")]
    return (compare_names("crate table", crates,
                          [package_name(root, m) for m in workspace_members(root)])
            + compare_names("TLA+ list", models, tla_models(root)))


def run(root, fix):
    """Return (problems left, repairs made)."""
    counts = derive_counts(root)
    source = read(root, DIAGRAM)
    left, repaired = [], []
    for path in documents(root):
        text = read(root, path)
        check = check_rst_counts if path.endswith(".rst") else check_counts
        fixable, other, fixed = check(path, text, counts)
        if path == README:
            for name in counts:
                if f"<!--count:{name}-->" not in text:
                    other.append(f"{README}: no marker for {name}")
            more_fixable, more_other, fixed = check_link(fixed, source)
            fixable += more_fixable
            other += more_other + check_lists(root, text)
        left += other
        if not fix:
            left += fixable
        elif fixable:
            with open(os.path.join(root, path), "w", encoding="utf-8") as fh:
                fh.write(fixed)
            repaired += fixable
    return left, repaired


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n", 1)[0])
    parser.add_argument("--fix", action="store_true",
                        help="rewrite wrong numbers and the picture link")
    parser.add_argument("--list", action="store_true", help="print the counts and stop")
    parser.add_argument("--root", default=REPO_ROOT, help="repository to check")
    args = parser.parse_args(argv)
    try:
        if args.list:
            for name, (value, rule) in derive_counts(args.root).items():
                print(f"{name:18} {value:>6,}  {rule}")
            return 0
        left, repaired = run(args.root, args.fix)
    except CheckError as err:
        print(f"error: {err}", file=sys.stderr)
        return 2
    for line in repaired:
        print(f"fixed: {line}")
    for line in left:
        print(f"error: {line}", file=sys.stderr)
    if left:
        if not args.fix:
            print("Run scripts/check_docs_counts.py --fix to correct numbers and the "
                  "picture link.", file=sys.stderr)
        return 1
    print("Numbers, lists and picture link agree with the source.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
