#!/usr/bin/env python3
"""Write the list of crates in the released binaries, with their licences.

Spec: release-process. The binaries are the kernels, the kernel inside each
archive and the container of `ci/release-files.toml`. For each one Cargo is
asked which crates it links (`cargo tree`, normal dependencies only, for that
target and with the features that the release builds it with: the default
ones, or those of the `[[archive]]` entry).

    license_list.py --out THIRD-PARTY-LICENSES.md
        Write the list. Fails if a crate has no licence in its manifest.

    license_list.py --out FILE --verify
        Also ask Cargo in a second way (`cargo build --unit-graph`, which
        plans the build without doing it) which crates it would compile for
        each binary, and fail if one of them is not in the list.

The Rust toolchain's own libraries are named as a group, not crate by crate.
"""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import argparse
import json
import pathlib
import re
import subprocess
import sys

sys.dont_write_bytecode = True  # no __pycache__ beside the scripts
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import release_files  # noqa: E402  (same folder)

ROOT = pathlib.Path(__file__).resolve().parent.parent
TREE_FORMAT = "{p}|{l}|{r}"
TREE_LINE = re.compile(r"^(?P<name>\S+) v(?P<version>\S+)(?P<notes>(?: \([^)]*\))*)$")

TOOLCHAIN = """\
## From the Rust toolchain

Every binary also contains code of the Rust toolchain that built it
(`rust-toolchain.toml` names the version). It is not listed crate by crate:

- Kernels: `core`, `alloc` and `compiler_builtins`, built from the
  toolchain's source. Licence: MIT OR Apache-2.0; `compiler_builtins` also
  holds code under the Apache-2.0 licence with LLVM exception.
- Container: the standard library `std` with the crates it is built from,
  under MIT OR Apache-2.0 and other permissive licences
  (<https://github.com/rust-lang/rust/blob/master/COPYRIGHT>), and the C
  library musl, which is linked statically (MIT, <https://musl.libc.org/>).
"""


class LicenceError(Exception):
    """The list cannot be written or is not complete."""


def builds(release_list):
    """(binary, package, target) for every released binary."""
    result = [
        (kernel["name"], kernel["package"], kernel["target"])
        for kernel in release_list["kernels"]
    ]
    for archive in release_list.get("archives", []):
        result.append((archive_binary(archive), archive["package"], archive["target"]))
    container = release_list["container"]
    for platform, target in zip(container["platforms"], container["targets"], strict=True):
        result.append((f"container ({platform})", container["package"], target))
    return result


def archive_binary(archive):
    """How the list calls the kernel inside an archive."""
    return f"{archive['bin']} in {archive['name'].replace('{version}', '*')}"


def feature_options(release_list):
    """{binary: (options for `cargo tree`, more options for the build plan)}
    for the binaries that are not built with the default features."""
    return {
        archive_binary(archive): (
            ["--no-default-features", "--features", archive["features"]],
            ["--bin", archive["bin"]],
        )
        for archive in release_list.get("archives", [])
    }


def run_cargo(root, arguments):
    result = subprocess.run(
        # CI sets CARGO_TERM_COLOR=always, and colour codes would end up in the list.
        ["cargo", "--color", "never", *arguments], cwd=root, capture_output=True, text=True, check=False,
    )
    if result.returncode != 0:
        raise LicenceError(f"cargo {' '.join(arguments)} failed:\n{result.stderr.strip()}")
    return result.stdout


def parse_tree(output):
    """Crates of one `cargo tree` call: {(name, version): (licence, where, repository)}."""
    crates = {}
    for raw in output.splitlines():
        # Cargo marks a crate that it has shown before with " (*)" at the end.
        line = raw.strip().removesuffix(" (*)")
        if not line:
            continue
        package, _, rest = line.partition("|")
        licence, _, repository = rest.partition("|")
        match = TREE_LINE.match(package)
        if not match:
            raise LicenceError(f"cannot read this line of cargo tree: {raw!r}")
        # Cargo shows a crate of this repository with its folder in brackets,
        # and a procedural macro with "(proc-macro)", which is not a place.
        notes = re.findall(r"\(([^)]*)\)", match.group("notes"))
        local = any(
            note != "proc-macro" and not note.startswith(("http", "registry"))
            for note in notes
        )
        crates[(match.group("name"), match.group("version"))] = (
            licence.strip(), "local" if local else "registry", repository.strip(),
        )
    return crates


def crates_of(root, package, target, features=()):
    return parse_tree(run_cargo(root, [
        "tree", "--locked", "-p", package, "--target", target, *features,
        "-e", "normal", "--prefix", "none", "--format", TREE_FORMAT,
    ]))


def parse_package_id(package_id):
    """(name, version) from an id like `registry+https://…#libc@0.2.189`."""
    front, _, fragment = package_id.rpartition("#")
    if "@" in fragment:
        name, _, version = fragment.rpartition("@")
    else:
        name, version = front.rstrip("/").rsplit("/", 1)[-1], fragment
    return name, version


def planned_crates(root, package, target, features=()):
    """Crates that Cargo would compile for the target itself (not for the build host)."""
    graph = json.loads(run_cargo(root, [
        "build", "--locked", "--release", "-p", package, "--target", target, *features,
        "--unit-graph", "-Z", "unstable-options",
    ]))
    crates = set()
    for unit in graph["units"]:
        if unit.get("platform") != target or unit.get("mode") != "build":
            continue
        if "custom-build" in unit["target"]["kind"]:
            continue
        crates.add(parse_package_id(unit["pkg_id"]))
    return crates


def collect(root, release_list, verify):
    """{(name, version): {"licence", "place", "repository", "binaries": [...]}}."""
    table = {}
    options = feature_options(release_list)
    for binary, package, target in builds(release_list):
        features, only_bin = options.get(binary, ([], []))
        listed = crates_of(root, package, target, features)
        if verify:
            planned = planned_crates(root, package, target, [*features, *only_bin])
            if not planned:
                raise LicenceError(f"Cargo plans no crate for {binary}; the check is broken")
            missing = sorted(planned - set(listed))
            if missing:
                names = ", ".join(f"{name} {version}" for name, version in missing)
                raise LicenceError(f"{binary} would be built from crates that the list lacks: {names}")
            print(f"license-list: {binary}: {len(listed)} crates listed, "
                  f"{len(planned)} planned by Cargo, none missing")
        for key, (licence, place, repository) in listed.items():
            entry = table.setdefault(key, {
                "licence": licence, "place": place, "repository": repository, "binaries": [],
            })
            entry["binaries"].append(binary)
    without = sorted(f"{name} {version}" for (name, version), entry in table.items()
                     if not entry["licence"])
    if without:
        raise LicenceError(f"no licence in the manifest of: {', '.join(without)}")
    return table


def render(table, all_binaries):
    def rows(place):
        lines = []
        for (name, version), entry in sorted(table.items()):
            if entry["place"] != place:
                continue
            where = "all" if entry["binaries"] == all_binaries else ", ".join(entry["binaries"])
            source = entry["repository"] or "—"
            lines.append(f"| `{name}` | {version} | {entry['licence']} | {where} | {source} |")
        return lines

    head = ["| Crate | Version | Licence | In | Source |", "|---|---|---|---|---|"]
    third = rows("registry")
    own = rows("local")
    parts = [
        "# Licences of the crates in the released binaries",
        "",
        "Written by `scripts/license_list.py` from Cargo's dependency data; do not edit.",
        "",
        f"Binaries: {', '.join(all_binaries)}.",
        "",
        "## Third-party crates",
        "",
    ]
    parts += head + third if third else ["None."]
    parts += [
        "",
        "## SmallAIOS crates",
        "",
        "The licence text is the file `LICENSE` of the source.",
        "",
    ]
    parts += head + own
    parts += ["", TOOLCHAIN]
    return "\n".join(parts)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--root", default=str(ROOT))
    parser.add_argument("--list", default=release_files.DEFAULT_LIST)
    parser.add_argument("--out", required=True)
    parser.add_argument("--verify", action="store_true")
    args = parser.parse_args(argv)
    root = pathlib.Path(args.root)
    try:
        release_list = release_files.load_list(root / args.list)
        table = collect(root, release_list, args.verify)
    except (LicenceError, release_files.ListError) as error:
        print(f"license-list: {error}")
        return 1
    binaries = [binary for binary, _, _ in builds(release_list)]
    out = pathlib.Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(render(table, binaries), encoding="utf-8")
    third = sum(1 for entry in table.values() if entry["place"] == "registry")
    print(f"license-list: wrote {out}: {len(table)} crates, {third} of them third-party")
    return 0


if __name__ == "__main__":
    sys.exit(main())
