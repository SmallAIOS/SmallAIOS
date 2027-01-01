#!/usr/bin/env python3
"""The files of a release: one list, and a check that nothing is missing.

Spec: release-process. The list is `ci/release-files.toml`.

    release_files.py matrix
        Print the kernels of the list as a GitHub Actions matrix. An
        `[[archive]]` entry is not in it: its own script builds and checks
        it (`scripts/orin_archive.py` for the Orin NX).

    release_files.py containers
        Print the container image and its platforms as JSON.

    release_files.py test-result --name NAME --commit SHA --log FILE
            --runner linux|macos
        Read the log of `scripts/test_matrix.py` and write a test result
        file, but only if no group failed and every group passed that
        `ci/test-matrix.toml` has for this runner. A skipped group stops it.

    release_files.py notes --version V
        Check on your own machine, before a rehearsal, that Cargo.toml has
        version V, that CHANGELOG.md has one dated section for V, and that the
        notes for V exist, are no draft and have no link that leads nowhere.

    release_files.py release-text --version V --repository OWNER/NAME --out FILE
        Write the notes as the text of the release page: a link to a file of
        the repository becomes a full link to that file at the tag vV. A
        relative link does not work on the release page.

    release_files.py image-tags --version V --image IMAGE
            --marked-prerelease true|false --published "v0.2.0 v0.2.1 ..."
        Print the tags under which the container image of V is pushed.
        `latest` and the minor tag move only for a full release that is not
        older than the releases published so far.

    release_files.py assemble --version V --commit SHA --artifacts DIR --out DIR
        Check the version, the changelog, the notes, every listed file and every
        test result. A kernel must be an ELF file for its target. Only if all are there: copy the files to DIR and write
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
import struct
import sys
import tomllib

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import test_matrix  # noqa: E402  (same folder)

ROOT = pathlib.Path(__file__).resolve().parent.parent
DEFAULT_LIST = "ci/release-files.toml"
TEST_MATRIX = "ci/test-matrix.toml"
CHECKSUM_FILE = "SHA256SUMS"
CHANGELOG = "CHANGELOG.md"
VERSION = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$")
COMMIT = re.compile(r"^[0-9a-f]{40}$")
FILE_NAME = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
REPOSITORY = re.compile(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$")
# Notes with this text are a draft: a figure or a statement still waits for
# its record. Such notes must not become a release. The words may be split
# over two lines, also inside a quote or between emphasis marks.
OPEN_MARK = "to be confirmed"
OPEN_MARK_PATTERN = re.compile(r"to[\s>*_]+be[\s>*_]+confirmed", re.IGNORECASE)
DRAFT_BLOCK = re.compile(r"^[ \t]*>[ \t]*\*\*Draft\b", re.IGNORECASE | re.MULTILINE)
# The target of a Markdown link: [text](target) or [text](target "title").
LINK = re.compile(r"\]\(\s*<?([^)\s>]+)>?(\s+\"[^\"]*\")?\s*\)")
SCHEME = re.compile(r"^[A-Za-z][A-Za-z0-9+.-]*:")
FENCE = re.compile(r"^\s*(```|~~~)")
TEST_LINE = "[test-matrix]"
KERNEL_KEYS = ("name", "target", "package", "rustflags")
# The machine number in the ELF header (e_machine) for the first part of a
# kernel's target.
ELF_MACHINES = {"aarch64": 183, "riscv64gc": 243, "x86_64": 62}
# An archive is made by a script of its own from one kernel build. Its name
# has the version in it.
ARCHIVE_KEYS = ("name", "script", "target", "package", "bin", "features", "rustflags")


class ListError(Exception):
    """The list itself is wrong."""


def load_list(path):
    with open(path, "rb") as handle:
        data = tomllib.load(handle)
    kernels = data.get("kernel", [])
    generated = data.get("generated", [])
    archives = data.get("archive", [])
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
        target = kernel.get("target")
        if target and target.split("-")[0] not in ELF_MACHINES:
            problems.append(f"no ELF machine number is known for the target {target}; "
                            "add it to ELF_MACHINES in scripts/release_files.py")
    for archive in archives:
        for key in ARCHIVE_KEYS:
            if not archive.get(key):
                problems.append(f"an [[archive]] entry has no `{key}`: {archive}")
        if "{version}" not in archive.get("name", ""):
            problems.append(f"the name of an [[archive]] must have {{version}} in it: {archive}")
    for key in ("image", "package", "platforms", "targets"):
        if not container.get(key):
            problems.append(f"[container] has no `{key}`")
    names = [entry.get("name", "") for entry in kernels + generated + results]
    names += [entry.get("name", "").replace("{version}", "0.0.0") for entry in archives]
    for name in names:
        if not FILE_NAME.match(name):
            problems.append(f"not a plain file name: {name!r}")
        if name == CHECKSUM_FILE:
            problems.append(f"{CHECKSUM_FILE} is written by this script; do not list it")
    for name in sorted({name for name in names if names.count(name) > 1}):
        problems.append(f"listed twice: {name}")
    if not kernels and not generated and not archives:
        problems.append("the list names no release file")
    if not results:
        problems.append("the list names no test result")
    if problems:
        raise ListError("; ".join(problems))
    return {
        "notes": notes,
        "kernels": kernels,
        "generated": generated,
        "archives": archives,
        "test_results": results,
        "container": container,
    }


def release_file_names(release_list, version):
    """The files of the release of `version`. An archive has it in its name."""
    names = [entry["name"] for entry in release_list["kernels"] + release_list["generated"]]
    return names + [entry["name"].format(version=version) for entry in release_list["archives"]]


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


def line_of(text, position):
    return text.count("\n", 0, position) + 1


def repository_path(root, notes_relative, target):
    """Where a relative link of the notes leads: (path in the repository, anchor).

    The path is None if the link leaves the repository or leads to nothing.
    """
    path_part, mark, anchor = target.partition("#")
    folder = (root / notes_relative).parent
    resolved = (folder / path_part).resolve()
    if not resolved.is_relative_to(root) or not resolved.exists():
        return None, mark + anchor
    return resolved.relative_to(root).as_posix(), mark + anchor


def rewrite_links(text, change):
    """Call `change(target, line number)` for every relative link outside a
    code block and put its answer in the link's place."""
    lines = text.split("\n")
    in_code = False
    for index, line in enumerate(lines):
        if FENCE.match(line):
            in_code = not in_code
            continue
        if in_code:
            continue

        def replace(match, number=index + 1):
            target = match.group(1)
            if target.startswith("#") or SCHEME.match(target) or target.startswith("//"):
                return match.group(0)
            return f"]({change(target, number)}{match.group(2) or ''})"

        lines[index] = LINK.sub(replace, line)
    return "\n".join(lines)


def check_links(root, notes_relative, text):
    """Return a problem for every relative link that leads nowhere."""
    problems = []

    def look(target, number):
        path, _ = repository_path(root, notes_relative, target)
        if path is None:
            problems.append(
                f"{notes_relative}, line {number}: the link {target} leads to no file "
                "of the repository"
            )
        return target

    rewrite_links(text, look)
    return problems


def release_text(root, release_list, version, repository, server="https://github.com"):
    """The notes as the text of the release page, with full links at the tag."""
    relative = release_list["notes"].format(version=version)
    text = (root / relative).read_text(encoding="utf-8")

    def full(target, _number):
        path, anchor = repository_path(root, relative, target)
        kind = "tree" if (root / path).is_dir() else "blob"
        return f"{server}/{repository}/{kind}/v{version}/{path}{anchor}"

    return rewrite_links(text, full)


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
    open_lines = sorted(
        {line_of(text, match.start()) for match in OPEN_MARK_PATTERN.finditer(text)}
    )
    if open_lines:
        shown = ", ".join(str(number) for number in open_lines[:10])
        more = "" if len(open_lines) <= 10 else f" and {len(open_lines) - 10} more"
        problems.append(
            f"{relative} is still a draft: \"{OPEN_MARK}\" in {len(open_lines)} "
            f"line(s): {shown}{more}"
        )
    block = DRAFT_BLOCK.search(text)
    if block:
        problems.append(
            f"{relative} is still a draft: the block \"**Draft.**\" in line "
            f"{line_of(text, block.start())} is still there"
        )
    problems.extend(check_links(root, relative, text))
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


def check_changelog(root, version):
    """Return the problems of the changelog's section for this version.

    Only the form of the date is checked. That it is the day of the tag is a
    step of docs/release-runbook.md, because a rehearsal comes before that day.
    """
    path = root / CHANGELOG
    if not path.is_file():
        return [f"{CHANGELOG} is missing"]
    start = f"## [{version}]"
    headings = [line.rstrip() for line in path.read_text(encoding="utf-8").splitlines()
                if line.startswith(start)]
    if len(headings) != 1:
        return [f"{CHANGELOG} must have one section \"{start}\"; it has {len(headings)}"]
    if not re.fullmatch(r" - [0-9]{4}-[0-9]{2}-[0-9]{2}", headings[0][len(start):]):
        return [f"{CHANGELOG}: the heading must be \"{start} - YYYY-MM-DD\"; "
                f"it is: {headings[0]!r}"]
    return []


def check_version_and_notes(root, release_list, version):
    """Return the problems of the version, the manifest, the changelog and the notes."""
    if not VERSION.match(version):
        return [f"not a version like 0.3.0 or 0.3.0-rc1: {version!r}"]
    problems = []
    in_manifest = workspace_version(root)
    if in_manifest != version:
        problems.append(
            f"the version to release is {version}, but Cargo.toml says {in_manifest}"
        )
    problems.extend(check_changelog(root, version))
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
        f"release-files: Cargo.toml and {CHANGELOG} have {args.version}, and "
        f"{release_list['notes'].format(version=args.version)} is there and no draft"
    )
    return 0


def write_release_text(args):
    root = pathlib.Path(args.root).resolve()
    release_list = load_list(root / args.list)
    problems = check_version_and_notes(root, release_list, args.version)
    if not REPOSITORY.match(args.repository):
        problems.append(f"not a repository like owner/name: {args.repository!r}")
    if problems:
        print(f"release-files: {len(problems)} problem(s), nothing was written:")
        for problem in problems:
            print(f"  - {problem}")
        return 1
    text = release_text(root, release_list, args.version, args.repository)
    left = []
    rewrite_links(text, lambda target, number: left.append((number, target)) or target)
    if left:
        print(f"release-files: relative links are left in the text: {left}")
        return 1
    target = pathlib.Path(args.out)
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(text, encoding="utf-8")
    print(f"release-files: wrote {target}, links lead to {args.repository} at v{args.version}")
    return 0


def version_key(text):
    """(major, minor, patch) of a full release like 0.3.0 or v0.3.0, else None."""
    match = re.match(r"^v?([0-9]+)\.([0-9]+)\.([0-9]+)$", text)
    return tuple(int(part) for part in match.groups()) if match else None


def image_tags(version, image, marked_prerelease, published):
    """The tags for the image of `version`, and a reason for each tag left out.

    `published` are the tags of the releases that are public and no
    pre-release; the release that is being published may be among them.
    """
    tags = [f"{image}:{version}"]
    own = version_key(version)
    if own is None:
        return tags, [f"{version} is a pre-release by its name: only its own tag"]
    if marked_prerelease:
        return tags, [f"the release v{version} is marked as a pre-release: only its own tag"]
    others = [key for key in map(version_key, published) if key is not None]
    reasons = []
    newer_in_minor = [key for key in others if key[:2] == own[:2] and key > own]
    if newer_in_minor:
        newest = ".".join(str(part) for part in max(newer_in_minor))
        reasons.append(f"{newest} is published and newer: the tag {own[0]}.{own[1]} stays")
    else:
        tags.append(f"{image}:{own[0]}.{own[1]}")
    newer = [key for key in others if key > own]
    if newer:
        newest = ".".join(str(part) for part in max(newer))
        reasons.append(f"{newest} is published and newer: the tag latest stays")
    else:
        tags.append(f"{image}:latest")
    return tags, reasons


def print_image_tags(args):
    if not VERSION.match(args.version):
        print(f"release-files: not a version like 0.3.0 or 0.3.0-rc1: {args.version!r}",
              file=sys.stderr)
        return 1
    if args.marked_prerelease not in ("true", "false"):
        print(f"release-files: --marked-prerelease must be true or false, "
              f"not {args.marked_prerelease!r}", file=sys.stderr)
        return 1
    tags, reasons = image_tags(
        args.version, args.image, args.marked_prerelease == "true", args.published.split()
    )
    for reason in reasons:
        print(f"release-files: {reason}", file=sys.stderr)
    print("\n".join(tags))
    return 0


def check_kernel(path, name, target):
    """Return the problems of a kernel file: it must be ELF for its target."""
    with open(path, "rb") as handle:
        header = handle.read(64)
    # 64-bit, little-endian; all targets of the list are.
    if len(header) < 64 or header[:6] != b"\x7fELF\x02\x01":
        return [f"the release file is no 64-bit ELF file: {name}"]
    machine = struct.unpack_from("<H", header, 18)[0]
    expected = ELF_MACHINES[target.split("-")[0]]
    if machine != expected:
        return [f"the release file {name} is for ELF machine {machine}, "
                f"but {target} is {expected}"]
    return []


def assemble(args):
    root = pathlib.Path(args.root).resolve()
    artifacts = pathlib.Path(args.artifacts)
    out = pathlib.Path(args.out)
    release_list = load_list(root / args.list)
    problems = check_version_and_notes(root, release_list, args.version)
    if not COMMIT.match(args.commit):
        problems.append(f"not a full commit id: {args.commit!r}")

    names = release_file_names(release_list, args.version)
    targets = {kernel["name"]: kernel["target"] for kernel in release_list["kernels"]}
    for name in names:
        source = artifacts / name / name
        if not source.is_file():
            problems.append(f"the release file is missing: {name}")
        elif source.stat().st_size == 0:
            problems.append(f"the release file is empty: {name}")
        elif name in targets:
            problems.extend(check_kernel(source, name, targets[name]))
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


def expected_groups(root, runner):
    """The test groups that a release needs from this runner.

    The same choice as `test_matrix.py --run-all`, but without a look at the
    machine: a group with a wrong `host_arch` is then missed and not skipped.
    Each group that is not for macOS belongs to the Linux job.
    """
    groups, _ = test_matrix.load_matrix(root / TEST_MATRIX)
    return sorted(
        name for name, group in groups.items()
        if (group.get("ci", True) or group.get("test_targets"))
        and test_matrix.on_runner(group, ["macos"]) == (runner == "macos")
    )


def write_test_result(args):
    if not FILE_NAME.match(args.name):
        print(f"release-files: not a plain file name: {args.name!r}")
        return 1
    if not COMMIT.match(args.commit):
        print(f"release-files: not a full commit id: {args.commit!r}")
        return 1
    # The result is read from the log of scripts/test_matrix.py. Each group
    # ends with one line: "OK — n tests executed", "FAIL ..." or "SKIPPED ...".
    log = pathlib.Path(args.log).read_text(encoding="utf-8", errors="replace")
    summary = [line for line in log.splitlines() if line.startswith(TEST_LINE)]
    passed = {
        match.group(1) for match in
        (re.match(r"\[test-matrix\] group '([^']+)': OK — [1-9][0-9]* tests executed", line)
         for line in summary)
        if match
    }
    failed = [line for line in summary if "FAIL" in line]
    if failed:
        print(f"release-files: {args.log} shows {len(failed)} failed line(s); no result written:")
        for line in failed:
            print(f"  {line}")
        return 1
    if not passed:
        print(
            f"release-files: {args.log} shows no test group that passed "
            f"({len(summary)} line(s) of the test matrix); no result written"
        )
        return 1
    expected = expected_groups(pathlib.Path(args.root).resolve(), args.runner)
    missed = [name for name in expected if name not in passed]
    if missed or not expected:
        print(
            f"release-files: {TEST_MATRIX} has {len(expected)} group(s) for {args.runner}, and "
            f"{args.log} shows no pass of: {', '.join(missed) or '(no group)'}; no result written"
        )
        return 1
    lines = [f"commit: {args.commit}\n", "result: passed\n", f"groups passed: {len(passed)}\n", "\n"]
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
    result.add_argument("--log", required=True)
    result.add_argument("--runner", required=True, choices=("linux", "macos"))
    result.add_argument("--out", default=".")
    only_notes = commands.add_parser("notes")
    only_notes.add_argument("--version", required=True)
    text = commands.add_parser("release-text")
    text.add_argument("--version", required=True)
    text.add_argument("--repository", required=True)
    text.add_argument("--out", required=True)
    tags = commands.add_parser("image-tags")
    tags.add_argument("--version", required=True)
    tags.add_argument("--image", required=True)
    tags.add_argument("--marked-prerelease", required=True)
    tags.add_argument("--published", default="")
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
        if args.command == "release-text":
            return write_release_text(args)
        if args.command == "image-tags":
            return print_image_tags(args)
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
