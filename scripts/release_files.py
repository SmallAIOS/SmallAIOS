#!/usr/bin/env python3
"""The files of a release: one list, and a check that nothing is missing.

Spec: release-process. The list is `ci/release-files.toml`.

    release_files.py matrix
        Print the kernels of the list as a GitHub Actions matrix.

    release_files.py containers
        Print the container image and its platforms as JSON.

    release_files.py test-result --name NAME --commit SHA [--log FILE]
        Write a test result file. Call it only after the tests have passed.

    release_files.py notes --version V
        Check on your own machine, before a rehearsal, that Cargo.toml has
        version V and that the notes for V exist and are no draft.

    release_files.py assemble --version V --commit SHA --artifacts DIR --out DIR
        Check the version, the notes, every listed file and every test
        result. Only if all are there: copy the files to DIR and write
        SHA256SUMS. Any problem is printed with the name of what is missing,
        and the exit code is 1.

`--artifacts` has the layout that `actions/download-artifact` gives without a
name: one folder for each artifact, with the file of the same name inside.
"""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import argparse
import hashlib
import json
import pathlib
import re
import shutil
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parent.parent
DEFAULT_LIST = "ci/release-files.toml"
CHECKSUM_FILE = "SHA256SUMS"
VERSION = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$")
COMMIT = re.compile(r"^[0-9a-f]{40}$")
FILE_NAME = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
# Notes with this text are a draft: a figure or a statement still waits for
# its record. Such notes must not become a release.
OPEN_MARK = "to be confirmed"
KERNEL_KEYS = ("name", "target", "package", "rustflags")


class ListError(Exception):
    """The list itself is wrong."""


def load_list(path):
    with open(path, "rb") as handle:
        data = tomllib.load(handle)
    kernels = data.get("kernel", [])
    generated = data.get("generated", [])
    results = data.get("test_result", [])
    container = data.get("container", {})
    notes = data.get("notes", "")
    problems = []
    if "{version}" not in notes:
        problems.append("`notes` must be a path with {version} in it")
    for kernel in kernels:
        for key in KERNEL_KEYS:
            if not kernel.get(key):
                problems.append(f"a [[kernel]] entry has no `{key}`: {kernel}")
    for key in ("image", "package", "platforms", "targets"):
        if not container.get(key):
            problems.append(f"[container] has no `{key}`")
    names = [entry.get("name", "") for entry in kernels + generated + results]
    for name in names:
        if not FILE_NAME.match(name):
            problems.append(f"not a plain file name: {name!r}")
        if name == CHECKSUM_FILE:
            problems.append(f"{CHECKSUM_FILE} is written by this script; do not list it")
    for name in sorted({name for name in names if names.count(name) > 1}):
        problems.append(f"listed twice: {name}")
    if not kernels and not generated:
        problems.append("the list names no release file")
    if not results:
        problems.append("the list names no test result")
    if problems:
        raise ListError("; ".join(problems))
    return {
        "notes": notes,
        "kernels": kernels,
        "generated": generated,
        "test_results": results,
        "container": container,
    }


def release_file_names(release_list):
    return [entry["name"] for entry in release_list["kernels"] + release_list["generated"]]


def workspace_version(root):
    with open(root / "Cargo.toml", "rb") as handle:
        manifest = tomllib.load(handle)
    return manifest.get("workspace", {}).get("package", {}).get("version", "")


def sha256_of(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def check_notes(root, release_list, version):
    """Return the problems of the notes for this version."""
    relative = release_list["notes"].format(version=version)
    path = root / relative
    if not path.is_file():
        return [f"the release notes are missing: {relative}"]
    text = path.read_text(encoding="utf-8")
    if not text.strip():
        return [f"the release notes are empty: {relative}"]
    problems = []
    first = text.lstrip().splitlines()[0]
    if not first.startswith("# ") or f"v{version}" not in first.split():
        problems.append(
            f"the first line of {relative} must be a heading with v{version}; it is: {first!r}"
        )
    open_lines = [
        number
        for number, line in enumerate(text.splitlines(), start=1)
        if OPEN_MARK in line.lower()
    ]
    if open_lines:
        shown = ", ".join(str(number) for number in open_lines[:10])
        more = "" if len(open_lines) <= 10 else f" and {len(open_lines) - 10} more"
        problems.append(
            f"{relative} is still a draft: \"{OPEN_MARK}\" in {len(open_lines)} "
            f"line(s): {shown}{more}"
        )
    return problems


def check_test_result(path, name, commit):
    """Return the problems of one test result file."""
    if not path.is_file():
        return [f"the test result is missing: {name}"]
    fields = {}
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        if ":" in line:
            key, _, value = line.partition(":")
            fields.setdefault(key.strip(), value.strip())
    problems = []
    if fields.get("result") != "passed":
        problems.append(f"the test result {name} does not say \"result: passed\"")
    if fields.get("commit") != commit:
        problems.append(
            f"the test result {name} is for commit {fields.get('commit', '(none)')}, "
            f"not for {commit}"
        )
    return problems


def check_version_and_notes(root, release_list, version):
    """Return the problems of the version, the manifest and the notes."""
    if not VERSION.match(version):
        return [f"not a version like 0.3.0 or 0.3.0-rc1: {version!r}"]
    problems = []
    in_manifest = workspace_version(root)
    if in_manifest != version:
        problems.append(
            f"the version to release is {version}, but Cargo.toml says {in_manifest}"
        )
    problems.extend(check_notes(root, release_list, version))
    return problems


def notes(args):
    root = pathlib.Path(args.root).resolve()
    release_list = load_list(root / args.list)
    problems = check_version_and_notes(root, release_list, args.version)
    if problems:
        print(f"release-files: {len(problems)} problem(s):")
        for problem in problems:
            print(f"  - {problem}")
        return 1
    print(
        f"release-files: Cargo.toml has {args.version}, and "
        f"{release_list['notes'].format(version=args.version)} is there and no draft"
    )
    return 0


def assemble(args):
    root = pathlib.Path(args.root).resolve()
    artifacts = pathlib.Path(args.artifacts)
    out = pathlib.Path(args.out)
    release_list = load_list(root / args.list)
    problems = check_version_and_notes(root, release_list, args.version)
    if not COMMIT.match(args.commit):
        problems.append(f"not a full commit id: {args.commit!r}")

    names = release_file_names(release_list)
    for name in names:
        source = artifacts / name / name
        if not source.is_file():
            problems.append(f"the release file is missing: {name}")
        elif source.stat().st_size == 0:
            problems.append(f"the release file is empty: {name}")
    for entry in release_list["test_results"]:
        name = entry["name"]
        problems.extend(check_test_result(artifacts / name / name, name, args.commit))

    if out.exists() and any(out.iterdir()):
        problems.append(f"the output folder is not empty: {out}")

    if problems:
        print(f"release-files: {len(problems)} problem(s), nothing was written:")
        for problem in problems:
            print(f"  - {problem}")
        return 1

    known = set(names) | {entry["name"] for entry in release_list["test_results"]}
    if artifacts.is_dir():
        for extra in sorted(p.name for p in artifacts.iterdir() if p.name not in known):
            print(f"release-files: not on the list, left out: {extra}")

    out.mkdir(parents=True, exist_ok=True)
    lines = []
    for name in sorted(names):
        shutil.copyfile(artifacts / name / name, out / name)
        digest = sha256_of(out / name)
        lines.append(f"{digest}  {name}\n")
        print(f"release-files: {name}: {(out / name).stat().st_size} bytes, sha256 {digest}")
    (out / CHECKSUM_FILE).write_text("".join(lines), encoding="utf-8")

    present = sorted(p.name for p in out.iterdir())
    expected = sorted(names + [CHECKSUM_FILE])
    if present != expected:
        print(f"release-files: {out} holds {present}, expected {expected}")
        return 1
    print(
        f"release-files: {len(names)} files and {CHECKSUM_FILE} for v{args.version} "
        f"are in {out}; notes: {release_list['notes'].format(version=args.version)}"
    )
    return 0


def write_test_result(args):
    if not FILE_NAME.match(args.name):
        print(f"release-files: not a plain file name: {args.name!r}")
        return 1
    if not COMMIT.match(args.commit):
        print(f"release-files: not a full commit id: {args.commit!r}")
        return 1
    lines = [f"commit: {args.commit}\n", "result: passed\n"]
    if args.log:
        log = pathlib.Path(args.log).read_text(encoding="utf-8", errors="replace")
        summary = [line for line in log.splitlines() if line.startswith("[test-matrix]")]
        if not summary:
            print(f"release-files: {args.log} has no line of the test matrix; no result written")
            return 1
        lines.append("\n")
        # A colon in these lines must not be read as a field of this file.
        lines.extend(f"  {line.replace(':', ' -')}\n" for line in summary)
    target = pathlib.Path(args.out) / args.name
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text("".join(lines), encoding="utf-8")
    print(f"release-files: wrote {target}")
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--root", default=str(ROOT), help="the repository")
    parser.add_argument("--list", default=DEFAULT_LIST, help="the list, relative to --root")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("matrix")
    commands.add_parser("containers")
    result = commands.add_parser("test-result")
    result.add_argument("--name", required=True)
    result.add_argument("--commit", required=True)
    result.add_argument("--log")
    result.add_argument("--out", default=".")
    only_notes = commands.add_parser("notes")
    only_notes.add_argument("--version", required=True)
    collect = commands.add_parser("assemble")
    collect.add_argument("--version", required=True)
    collect.add_argument("--commit", required=True)
    collect.add_argument("--artifacts", required=True)
    collect.add_argument("--out", required=True)
    args = parser.parse_args(argv)

    try:
        if args.command == "assemble":
            return assemble(args)
        if args.command == "notes":
            return notes(args)
        if args.command == "test-result":
            return write_test_result(args)
        release_list = load_list(pathlib.Path(args.root) / args.list)
    except ListError as error:
        print(f"release-files: {args.list}: {error}")
        return 1
    if args.command == "matrix":
        include = [{key: kernel[key] for key in KERNEL_KEYS} for kernel in release_list["kernels"]]
        print(json.dumps({"include": include}))
    else:
        container = release_list["container"]
        print(json.dumps({
            "image": container["image"],
            "platforms": ",".join(container["platforms"]),
        }))
    return 0


if __name__ == "__main__":
    sys.exit(main())
