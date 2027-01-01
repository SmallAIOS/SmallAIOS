#!/usr/bin/env python3
"""Check that openspec/ holds only what the openspec CLI reads.

Fails when:
  * openspec/ holds anything besides config.yaml, specs, changes and
    roadmap.toml (read by scripts/roadmap_sync.py). The CLI ignores other
    files, so specs put there are never validated.
  * openspec/specs/ holds anything besides <name>/spec.md.
  * a main spec has no Purpose, or still the placeholder that
    `openspec archive` writes for a new capability.
"""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import argparse
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parents[1]
REQUIRED = {"config.yaml", "specs", "changes"}
ALLOWED = REQUIRED | {"roadmap.toml"}
PURPOSE = re.compile(r"^## Purpose[ \t]*\n(.*?)(?=^## |\Z)", re.M | re.S)
PLACEHOLDER = re.compile(r"\A(TBD|TODO)\b|Update Purpose after archive", re.I)


def find_problems(openspec):
    """Return one message per problem below the given openspec directory."""
    problems = []
    for name in sorted(REQUIRED):
        if not (openspec / name).exists():
            problems.append(f"{openspec / name}: missing")
    if problems:
        return problems

    for entry in sorted(openspec.iterdir()):
        if entry.name not in ALLOWED:
            problems.append(
                f"{entry}: not read by the openspec CLI; specs belong in "
                "openspec/specs/, plans in openspec/changes/, other documents in docs/"
            )

    specs = sorted((openspec / "specs").iterdir())
    if not specs:
        problems.append(f"{openspec / 'specs'}: holds no specs")
    for entry in specs:
        spec = entry / "spec.md"
        if not spec.is_file():
            problems.append(f"{entry}: expected a directory with a spec.md")
            continue
        match = PURPOSE.search(spec.read_text(encoding="utf-8"))
        purpose = match.group(1).strip() if match else ""
        if not purpose:
            problems.append(f"{spec}: has no Purpose")
        elif PLACEHOLDER.search(purpose):
            problems.append(
                f"{spec}: Purpose is still a placeholder; write one to three "
                "sentences on what the capability is for"
            )
    return problems


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("openspec", nargs="?", type=pathlib.Path, default=ROOT / "openspec")
    openspec = parser.parse_args().openspec
    problems = find_problems(openspec)
    for problem in problems:
        print(f"FAIL: {problem}", file=sys.stderr)
    if problems:
        return 1
    count = sum(1 for _ in (openspec / "specs").iterdir())
    print(f"OK: openspec layout is clean, {count} main specs have a Purpose")
    return 0


if __name__ == "__main__":
    sys.exit(main())
