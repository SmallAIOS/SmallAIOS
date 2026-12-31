#!/usr/bin/env python3
"""Tests for the licence list. They do not call Cargo."""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import pathlib
import sys
import unittest

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import license_list  # noqa: E402  (same folder)

TREE = """\
demo-container v0.3.0 (/work/container)|Apache-2.0|https://example.org/demo
libc v0.2.189|MIT OR Apache-2.0|https://github.com/rust-lang/libc
demo-kernel v0.3.0 (/work/kernel)|Apache-2.0|https://example.org/demo
demo-macros v0.3.0 (proc-macro) (/work/macros)|Apache-2.0|
libc v0.2.189|MIT OR Apache-2.0|https://github.com/rust-lang/libc (*)
serde_derive v1.0.230 (proc-macro)|MIT OR Apache-2.0|https://github.com/serde-rs/serde
nameless v1.0.0||
"""
RELEASE_LIST = {
    "kernels": [{"name": "kernel-a", "package": "pkg-a", "target": "a-none"}],
    "container": {"package": "pkg-c", "platforms": ["linux/amd64", "linux/arm64"],
                  "targets": ["x86_64-musl", "aarch64-musl"]},
}


class LicenceListTests(unittest.TestCase):
    def test_tree_lines(self):
        crates = license_list.parse_tree(TREE)
        self.assertEqual(crates[("libc", "0.2.189")],
                         ("MIT OR Apache-2.0", "registry", "https://github.com/rust-lang/libc"))
        self.assertEqual(crates[("demo-kernel", "0.3.0")],
                         ("Apache-2.0", "local", "https://example.org/demo"))
        self.assertEqual(crates[("serde_derive", "1.0.230")][1], "registry")
        self.assertEqual(crates[("nameless", "1.0.0")], ("", "registry", ""))
        self.assertEqual(len(crates), 6)

    def test_local_proc_macro_is_local(self):
        crates = license_list.parse_tree(TREE)
        self.assertEqual(crates[("demo-macros", "0.3.0")][1], "local")

    def test_unreadable_line_is_an_error(self):
        with self.assertRaises(license_list.LicenceError):
            license_list.parse_tree("warning: something else\n")

    def test_package_ids(self):
        parse = license_list.parse_package_id
        self.assertEqual(
            parse("registry+https://github.com/rust-lang/crates.io-index#libc@0.2.189"),
            ("libc", "0.2.189"))
        self.assertEqual(parse("path+file:///work/kernel#demo-kernel@0.3.0"),
                         ("demo-kernel", "0.3.0"))
        self.assertEqual(parse("path+file:///work/demo-kernel#0.3.0"), ("demo-kernel", "0.3.0"))

    def test_builds_pair_platforms_with_targets(self):
        self.assertEqual(license_list.builds(RELEASE_LIST), [
            ("kernel-a", "pkg-a", "a-none"),
            ("container (linux/amd64)", "pkg-c", "x86_64-musl"),
            ("container (linux/arm64)", "pkg-c", "aarch64-musl"),
        ])

    def test_the_kernel_of_an_archive_is_listed_with_its_features(self):
        archive = {"name": "board-v{version}.zip", "package": "pkg-b", "target": "b-uefi",
                   "bin": "kernel-uefi", "features": "board,gpu"}
        release_list = dict(RELEASE_LIST, archives=[archive])
        binary = "kernel-uefi in board-v*.zip"
        self.assertEqual(license_list.builds(release_list)[1], (binary, "pkg-b", "b-uefi"))
        self.assertEqual(license_list.feature_options(release_list), {
            binary: (["--no-default-features", "--features", "board,gpu"],
                     ["--bin", "kernel-uefi"]),
        })
        self.assertEqual(license_list.feature_options(RELEASE_LIST), {})

    def test_render_names_every_crate_once(self):
        binaries = ["kernel-a", "container (linux/amd64)"]
        table = {
            ("libc", "0.2.189"): {"licence": "MIT OR Apache-2.0", "place": "registry",
                                  "repository": "https://github.com/rust-lang/libc",
                                  "binaries": ["container (linux/amd64)"]},
            ("demo-kernel", "0.3.0"): {"licence": "Apache-2.0", "place": "local",
                                       "repository": "", "binaries": list(binaries)},
        }
        text = license_list.render(table, binaries)
        self.assertEqual(text.count("| `libc` | 0.2.189 | MIT OR Apache-2.0 | "
                                    "container (linux/amd64) |"), 1)
        self.assertEqual(text.count("| `demo-kernel` | 0.3.0 | Apache-2.0 | all | — |"), 1)
        self.assertIn("## From the Rust toolchain", text)
        self.assertLess(text.index("`libc`"), text.index("## SmallAIOS crates"))

    def test_render_without_third_party_crates_says_none(self):
        table = {("demo-kernel", "0.3.0"): {"licence": "Apache-2.0", "place": "local",
                                           "repository": "", "binaries": ["kernel-a"]}}
        text = license_list.render(table, ["kernel-a"])
        self.assertIn("## Third-party crates\n\nNone.\n", text)


if __name__ == "__main__":
    unittest.main()
