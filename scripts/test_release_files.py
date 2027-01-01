#!/usr/bin/env python3
"""Tests for the release file list and its check."""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import hashlib
import json
import pathlib
import struct
import subprocess
import sys
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).resolve().parent / "release_files.py"
REPOSITORY = SCRIPT.parent.parent
COMMIT = "0123456789abcdef0123456789abcdef01234567"
OTHER_COMMIT = "f" * 40
LIST = """\
notes = "docs/releases/v{version}.md"

[[kernel]]
name = "kernel-a"
target = "aarch64-unknown-none"
package = "pkg-a"
rustflags = "-D warnings"

[[kernel]]
name = "kernel-b"
target = "riscv64gc-unknown-none-elf"
package = "pkg-b"
rustflags = "-D warnings -C link-arg=-Tb.ld"

[container]
image = "registry.example/demo"
package = "pkg-container"
platforms = ["linux/amd64", "linux/arm64"]
targets = ["x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl"]

[[generated]]
name = "LICENSES.md"

[[test_result]]
name = "test-result-linux.txt"

[[test_result]]
name = "test-result-macos.txt"
"""
MATRIX = """\
[[group]]
name = "default"
crates = ["a"]

[[group]]
name = "arch-pc"
crates = ["b"]
host_arch = "x86_64"

[[group]]
name = "by-hand"
crates = ["c"]
ci = false

[[group]]
name = "conformance"
crates = ["c"]
ci = false
test_targets = ["t"]

[[group]]
name = "arch-apple"
crates = ["d"]
runner = "macos-latest"
"""
DEFAULT_OK = "[test-matrix] group 'default': OK — 7320 tests executed (floor 5000)\n"
REST_OK = (
    "[test-matrix] group 'arch-pc': OK — 5 tests executed (floor 4)\n"
    "[test-matrix] group 'conformance': OK — 170 tests executed (floor 170)\n"
)
APPLE_SKIPPED = "[test-matrix] group 'arch-apple': SKIPPED on this host (needs macos-latest)\n"
APPLE_OK = "[test-matrix] group 'arch-apple': OK — 8 tests executed (floor 8)\n"
ARCHIVE = """
[[archive]]
name = "board-v{version}.zip"
script = "scripts/board_archive.py"
target = "b-unknown-uefi"
package = "pkg-b"
bin = "kernel-uefi"
features = "board,gpu"
rustflags = "-D warnings"
"""


def elf(machine):
    """The header of a 64-bit ELF file; the rest is zero."""
    return b"\x7fELF\x02\x01\x01" + bytes(9) + struct.pack("<HH", 2, machine) + bytes(44)


FILES = {"kernel-a": elf(183), "kernel-b": elf(243), "LICENSES.md": b"# Licences\n"}
RESULTS = ("test-result-linux.txt", "test-result-macos.txt")


class ReleaseFilesTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="release-files-test-")
        self.addCleanup(temporary.cleanup)
        self.root = pathlib.Path(temporary.name) / "repository"
        self.artifacts = pathlib.Path(temporary.name) / "artifacts"
        self.out = pathlib.Path(temporary.name) / "release"
        (self.root / "ci").mkdir(parents=True)
        (self.root / "docs/releases").mkdir(parents=True)
        self.list = self.root / "ci/release-files.toml"
        self.list.write_text(LIST, encoding="utf-8")
        self.matrix = self.root / "ci/test-matrix.toml"
        self.matrix.write_text(MATRIX, encoding="utf-8")
        self.manifest = self.root / "Cargo.toml"
        self.manifest.write_text('[workspace.package]\nversion = "0.3.0"\n', encoding="utf-8")
        self.changelog = self.root / "CHANGELOG.md"
        self.changelog.write_text("# Changelog\n\n## [0.3.0] - 2027-01-02\n\n- A line\n\n"
                                  "## [0.2.1] - 2026-04-11\n", encoding="utf-8")
        self.notes = self.root / "docs/releases/v0.3.0.md"
        self.notes.write_text("# Demo v0.3.0\n\nIt works.\n", encoding="utf-8")
        for name, content in FILES.items():
            self.put(name, content)
        for name in RESULTS:
            self.put(name, f"commit: {COMMIT}\nresult: passed\n".encode())

    def put(self, name, content):
        (self.artifacts / name).mkdir(parents=True, exist_ok=True)
        (self.artifacts / name / name).write_bytes(content)

    def run_script(self, *arguments):
        return subprocess.run(
            [sys.executable, str(SCRIPT), "--root", str(self.root), *arguments],
            capture_output=True, text=True, check=False,
        )

    def assemble(self, version="0.3.0", commit=COMMIT):
        return self.run_script(
            "assemble", "--version", version, "--commit", commit,
            "--artifacts", str(self.artifacts), "--out", str(self.out),
        )

    def assert_stops(self, message, **arguments):
        result = self.assemble(**arguments)
        output = result.stdout + result.stderr
        self.assertEqual(result.returncode, 1, output)
        self.assertIn(message, output)
        self.assertIn("nothing was written", output)
        self.assertFalse(self.out.exists(), "a failed check must leave no release folder")

    def test_complete_release_gets_right_checksums(self):
        result = self.assemble()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(
            sorted(path.name for path in self.out.iterdir()),
            sorted([*FILES, "SHA256SUMS"]),
        )
        expected = "".join(
            f"{hashlib.sha256(FILES[name]).hexdigest()}  {name}\n" for name in sorted(FILES)
        )
        self.assertEqual((self.out / "SHA256SUMS").read_text(encoding="utf-8"), expected)
        for name, content in FILES.items():
            self.assertEqual((self.out / name).read_bytes(), content)

    def test_sha256sum_accepts_the_file_and_finds_a_changed_download(self):
        self.assertEqual(self.assemble().returncode, 0)
        command = ["sha256sum", "--check", "--strict", "SHA256SUMS"]
        good = subprocess.run(command, cwd=self.out, capture_output=True, text=True, check=False)
        self.assertEqual(good.returncode, 0, good.stdout + good.stderr)
        (self.out / "kernel-b").write_bytes(b"changed on the way")
        bad = subprocess.run(command, cwd=self.out, capture_output=True, text=True, check=False)
        self.assertNotEqual(bad.returncode, 0)
        self.assertIn("kernel-b: FAILED", bad.stdout)

    def test_test_results_are_not_shipped(self):
        self.assertEqual(self.assemble().returncode, 0)
        for name in RESULTS:
            self.assertFalse((self.out / name).exists())

    def test_missing_kernel_stops_and_is_named(self):
        (self.artifacts / "kernel-b" / "kernel-b").unlink()
        self.assert_stops("the release file is missing: kernel-b")

    def test_missing_artifact_folder_stops(self):
        (self.artifacts / "kernel-a" / "kernel-a").unlink()
        (self.artifacts / "kernel-a").rmdir()
        self.assert_stops("the release file is missing: kernel-a")

    def test_missing_generated_file_stops(self):
        (self.artifacts / "LICENSES.md" / "LICENSES.md").unlink()
        self.assert_stops("the release file is missing: LICENSES.md")

    def test_empty_file_stops(self):
        self.put("kernel-a", b"")
        self.assert_stops("the release file is empty: kernel-a")

    def test_kernel_that_is_no_elf_file_stops(self):
        for content in (b"not a kernel\n" * 20, elf(183)[:20], b"\x7fELF\x01\x01" + elf(183)[6:]):
            self.put("kernel-a", content)
            self.assert_stops("the release file is no 64-bit ELF file: kernel-a")

    def test_swapped_kernels_stop(self):
        self.put("kernel-a", FILES["kernel-b"])
        self.put("kernel-b", FILES["kernel-a"])
        self.assert_stops("kernel-a is for ELF machine 243, but aarch64-unknown-none is 183")
        self.assert_stops("kernel-b is for ELF machine 183, but riscv64gc-unknown-none-elf is 243")

    def test_missing_notes_stop(self):
        self.notes.unlink()
        self.assert_stops("the release notes are missing: docs/releases/v0.3.0.md")

    def test_notes_of_another_version_do_not_count(self):
        self.notes.rename(self.root / "docs/releases/v0.2.9.md")
        self.assert_stops("the release notes are missing: docs/releases/v0.3.0.md")

    def test_empty_notes_stop(self):
        self.notes.write_text("\n\n", encoding="utf-8")
        self.assert_stops("the release notes are empty")

    def test_notes_with_another_heading_stop(self):
        self.notes.write_text("# Demo v0.2.1\n\nOld text.\n", encoding="utf-8")
        self.assert_stops("must be a heading with v0.3.0")

    def test_draft_notes_stop_and_name_the_lines(self):
        self.notes.write_text(
            "# Demo v0.3.0\n\nFast.\n\n8.49 tokens/s (To be confirmed from the record).\n",
            encoding="utf-8",
        )
        self.assert_stops('is still a draft: "to be confirmed" in 1 line(s): 5')

    def test_missing_changelog_stops(self):
        self.changelog.unlink()
        self.assert_stops("CHANGELOG.md is missing")

    def test_changelog_without_the_section_stops(self):
        self.changelog.write_text("## [0.3.0-rc1] - 2027-01-01\n## [0.2.1] - 2026-04-11\n",
                                  encoding="utf-8")
        self.assert_stops('must have one section "## [0.3.0]"; it has 0')
        result = self.run_script("notes", "--version", "0.3.0")
        self.assertEqual(result.returncode, 1)
        self.assertIn('must have one section "## [0.3.0]"', result.stdout)

    def test_changelog_with_the_section_twice_stops(self):
        self.changelog.write_text("## [0.3.0] - 2027-01-01\n## [0.3.0] - 2027-01-02\n",
                                  encoding="utf-8")
        self.assert_stops("it has 2")

    def test_changelog_section_without_a_date_stops(self):
        for heading in ("## [0.3.0]", "## [0.3.0] - soon", "## [0.3.0] - 2027-01-02 or later"):
            self.changelog.write_text(heading + "\n", encoding="utf-8")
            self.assert_stops("the heading must be")

    def test_missing_test_result_stops(self):
        (self.artifacts / "test-result-macos.txt" / "test-result-macos.txt").unlink()
        self.assert_stops("the test result is missing: test-result-macos.txt")

    def test_test_result_of_another_commit_stops(self):
        self.put("test-result-linux.txt", f"commit: {OTHER_COMMIT}\nresult: passed\n".encode())
        self.assert_stops(f"test-result-linux.txt is for commit {OTHER_COMMIT}")

    def test_test_result_that_did_not_pass_stops(self):
        self.put("test-result-linux.txt", f"commit: {COMMIT}\nresult: failed\n".encode())
        self.assert_stops('test-result-linux.txt does not say "result: passed"')

    def test_version_other_than_the_manifest_stops(self):
        self.manifest.write_text('[workspace.package]\nversion = "0.2.1"\n', encoding="utf-8")
        self.assert_stops("the version to release is 0.3.0, but Cargo.toml says 0.2.1")

    def test_version_with_a_v_stops(self):
        self.assert_stops("not a version like 0.3.0", version="v0.3.0")

    def test_short_commit_stops(self):
        self.assert_stops("not a full commit id", commit="0123abc")

    def test_all_problems_are_reported_at_once(self):
        self.notes.unlink()
        (self.artifacts / "kernel-a" / "kernel-a").unlink()
        (self.artifacts / "test-result-linux.txt" / "test-result-linux.txt").unlink()
        result = self.assemble()
        self.assertEqual(result.returncode, 1)
        for message in ("3 problem(s)", "kernel-a", "release notes are missing",
                        "test-result-linux.txt"):
            self.assertIn(message, result.stdout)

    def test_output_folder_with_content_stops(self):
        self.out.mkdir()
        (self.out / "old-kernel").write_bytes(b"left over")
        result = self.assemble()
        self.assertEqual(result.returncode, 1)
        self.assertIn("the output folder is not empty", result.stdout)
        self.assertFalse((self.out / "SHA256SUMS").exists())

    def test_artifact_not_on_the_list_is_left_out_and_named(self):
        self.put("kernel-c", b"not listed")
        result = self.assemble()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("not on the list, left out: kernel-c", result.stdout)
        self.assertFalse((self.out / "kernel-c").exists())
        self.assertNotIn("kernel-c", (self.out / "SHA256SUMS").read_text(encoding="utf-8"))

    def test_prerelease_version(self):
        self.changelog.write_text("## [0.3.0-rc1] - 2027-01-01\n", encoding="utf-8")
        self.manifest.write_text('[workspace.package]\nversion = "0.3.0-rc1"\n', encoding="utf-8")
        (self.root / "docs/releases/v0.3.0-rc1.md").write_text("# Demo v0.3.0-rc1\n", "utf-8")
        result = self.assemble(version="0.3.0-rc1")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_notes_command_passes_on_finished_notes(self):
        result = self.run_script("notes", "--version", "0.3.0")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("is there and no draft", result.stdout)

    def test_notes_command_names_every_problem(self):
        self.manifest.write_text('[workspace.package]\nversion = "0.2.1"\n', encoding="utf-8")
        self.notes.write_text("# Demo v0.3.0\n\nSpeed: to be confirmed.\n", encoding="utf-8")
        result = self.run_script("notes", "--version", "0.3.0")
        self.assertEqual(result.returncode, 1)
        self.assertIn("2 problem(s)", result.stdout)
        self.assertIn("Cargo.toml says 0.2.1", result.stdout)
        self.assertIn("is still a draft", result.stdout)

    def test_matrix_has_every_kernel(self):
        result = self.run_script("matrix")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), {"include": [
            {"name": "kernel-a", "target": "aarch64-unknown-none", "package": "pkg-a",
             "rustflags": "-D warnings"},
            {"name": "kernel-b", "target": "riscv64gc-unknown-none-elf", "package": "pkg-b",
             "rustflags": "-D warnings -C link-arg=-Tb.ld"},
        ]})

    def test_containers(self):
        result = self.run_script("containers")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), {
            "image": "registry.example/demo", "platforms": "linux/amd64,linux/arm64",
        })

    def assert_bad_list(self, text, message):
        self.list.write_text(text, encoding="utf-8")
        for command in (["matrix"], ["assemble", "--version", "0.3.0", "--commit", COMMIT,
                                     "--artifacts", str(self.artifacts),
                                     "--out", str(self.out)]):
            result = self.run_script(*command)
            self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
            self.assertIn(message, result.stdout)
        self.assertFalse(self.out.exists())

    def test_list_with_a_name_twice_is_rejected(self):
        self.assert_bad_list(LIST.replace('name = "kernel-b"', 'name = "kernel-a"'),
                             "listed twice: kernel-a")

    def test_list_with_a_path_as_name_is_rejected(self):
        self.assert_bad_list(LIST.replace('name = "LICENSES.md"', 'name = "../LICENSES.md"'),
                             "not a plain file name")

    def test_list_that_names_the_checksum_file_is_rejected(self):
        self.assert_bad_list(LIST.replace('name = "LICENSES.md"', 'name = "SHA256SUMS"'),
                             "do not list it")

    def test_kernel_without_target_is_rejected(self):
        self.assert_bad_list(LIST.replace('target = "aarch64-unknown-none"\n', ""),
                             "has no `target`")

    def test_kernel_for_an_unknown_machine_is_rejected(self):
        self.assert_bad_list(LIST.replace('"aarch64-unknown-none"', '"mips-unknown-none"'),
                             "no ELF machine number is known for the target mips-unknown-none")

    def with_archive(self):
        self.list.write_text(LIST + ARCHIVE, encoding="utf-8")

    def test_archive_is_a_release_file_with_the_version_in_its_name(self):
        self.with_archive()
        self.put("board-v0.3.0.zip", b"PK archive")
        result = self.assemble()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(sorted(path.name for path in self.out.iterdir()),
                         sorted([*FILES, "board-v0.3.0.zip", "SHA256SUMS"]))
        self.assertIn(f"{hashlib.sha256(b'PK archive').hexdigest()}  board-v0.3.0.zip\n",
                      (self.out / "SHA256SUMS").read_text(encoding="utf-8"))

    def test_missing_archive_stops_and_is_named(self):
        self.with_archive()
        self.assert_stops("the release file is missing: board-v0.3.0.zip")

    def test_archive_of_another_version_does_not_count(self):
        self.with_archive()
        self.put("board-v0.2.9.zip", b"PK archive")
        self.assert_stops("the release file is missing: board-v0.3.0.zip")

    def test_archive_without_the_version_in_its_name_is_rejected(self):
        self.assert_bad_list(LIST + ARCHIVE.replace("board-v{version}.zip", "board.zip"),
                             "must have {version} in it")

    def test_archive_without_its_script_is_rejected(self):
        self.assert_bad_list(LIST + ARCHIVE.replace('script = "scripts/board_archive.py"\n', ""),
                             "has no `script`")

    def test_list_without_test_results_is_rejected(self):
        self.assert_bad_list(LIST.split("[[test_result]]")[0], "names no test result")

    def test_write_test_result_is_accepted_by_the_check(self):
        logs = {"linux": "running 3 tests\n" + DEFAULT_OK + REST_OK + APPLE_SKIPPED,
                "macos": APPLE_OK}
        for name, (runner, text) in zip(RESULTS, logs.items()):
            (self.artifacts / name / name).unlink()
            log = self.root / "run.log"
            log.write_text(text, encoding="utf-8")
            result = self.run_script("test-result", "--name", name, "--commit", COMMIT,
                                     "--log", str(log), "--runner", runner,
                                     "--out", str(self.artifacts / name))
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        text = (self.artifacts / RESULTS[0] / RESULTS[0]).read_text(encoding="utf-8")
        self.assertIn("7320 tests executed", text)
        self.assertEqual(self.assemble().returncode, 0)

    def test_write_test_result_needs_a_test_run_in_the_log(self):
        log = self.root / "run.log"
        log.write_text("nothing ran\n", encoding="utf-8")
        result = self.run_script("test-result", "--name", "r.txt", "--commit", COMMIT,
                                 "--log", str(log), "--runner", "linux",
                                 "--out", str(self.root))
        self.assertEqual(result.returncode, 1)
        self.assertFalse((self.root / "r.txt").exists())

    def write_result(self, log_text, runner="linux"):
        log = self.root / "run.log"
        log.write_text(log_text, encoding="utf-8")
        result = self.run_script("test-result", "--name", "r.txt", "--commit", COMMIT,
                                 "--log", str(log), "--runner", runner,
                                 "--out", str(self.root))
        return result, (self.root / "r.txt")

    def test_write_test_result_refuses_a_log_with_a_failed_group(self):
        result, target = self.write_result(
            "[test-matrix] group 'default': OK — 7320 tests executed (floor 5000)\n"
            "[test-matrix] group 'x': FAIL (cargo exit 101)\n"
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("group 'x': FAIL", result.stdout)
        self.assertFalse(target.exists())

    def test_write_test_result_refuses_a_log_with_only_a_failed_group(self):
        result, target = self.write_result("[test-matrix] group 'x': FAIL (cargo exit 101)\n")
        self.assertEqual(result.returncode, 1)
        self.assertFalse(target.exists())

    def test_write_test_result_refuses_a_log_with_only_skipped_groups(self):
        result, target = self.write_result(
            "[test-matrix] group 'arch-apple': SKIPPED on this host (needs macOS)\n"
            "[test-matrix] group 'other': SKIPPED on this host (needs macOS)\n"
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("no test group that passed", result.stdout)
        self.assertFalse(target.exists())

    def test_write_test_result_refuses_a_group_with_zero_tests(self):
        result, target = self.write_result(
            "[test-matrix] group 'x': OK — 0 tests executed (floor 0)\n"
        )
        self.assertEqual(result.returncode, 1)
        self.assertFalse(target.exists())

    def test_write_test_result_accepts_a_skipped_macos_group_on_linux(self):
        result, target = self.write_result(DEFAULT_OK + REST_OK + APPLE_SKIPPED)
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertIn("groups passed: 3", target.read_text(encoding="utf-8"))

    def test_write_test_result_refuses_a_skipped_group_of_its_runner(self):
        result, target = self.write_result(
            "[test-matrix] group 'default': SKIPPED on this host (needs host_arch aarch64)\n"
            + REST_OK
        )
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("shows no pass of: default;", result.stdout)
        self.assertFalse(target.exists())

    def test_write_test_result_refuses_a_group_that_is_not_in_the_log(self):
        result, target = self.write_result(DEFAULT_OK)
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("shows no pass of: arch-pc, conformance;", result.stdout)
        self.assertFalse(target.exists())

    def test_write_test_result_on_macos_needs_the_macos_group(self):
        result, target = self.write_result(DEFAULT_OK + REST_OK + APPLE_SKIPPED, "macos")
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("shows no pass of: arch-apple;", result.stdout)
        self.assertFalse(target.exists())

    def test_write_test_result_refuses_a_matrix_without_a_group_for_the_runner(self):
        self.matrix.write_text(MATRIX.split('[[group]]\nname = "arch-apple"')[0], encoding="utf-8")
        result, target = self.write_result(DEFAULT_OK, "macos")
        self.assertEqual(result.returncode, 1, result.stdout)
        self.assertIn("has 0 group(s) for macos", result.stdout)
        self.assertFalse(target.exists())

    def test_write_test_result_needs_a_log(self):
        result = self.run_script("test-result", "--name", "r.txt", "--commit", COMMIT,
                                 "--runner", "linux", "--out", str(self.root))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("required: --log", result.stderr)
        self.assertFalse((self.root / "r.txt").exists())

    def test_draft_mark_split_over_two_lines_stops(self):
        self.notes.write_text(
            "# Demo v0.3.0\n\nThe speed is to be\nconfirmed from the record.\n",
            encoding="utf-8",
        )
        self.assert_stops('is still a draft: "to be confirmed" in 1 line(s): 3')

    def test_draft_mark_split_inside_a_quote_stops(self):
        self.notes.write_text(
            "# Demo v0.3.0\n\n> All of this is to\n> be **confirmed**.\n",
            encoding="utf-8",
        )
        self.assert_stops('is still a draft: "to be confirmed" in 1 line(s): 3')

    def test_draft_block_stops_without_the_mark(self):
        self.notes.write_text(
            "# Demo v0.3.0\n\n> **Draft.** These notes are not finished.\n\nIt works.\n",
            encoding="utf-8",
        )
        self.assert_stops('the block "**Draft.**" in line 3 is still there')

    def test_link_that_leads_nowhere_stops(self):
        self.notes.write_text(
            "# Demo v0.3.0\n\nSee the [guide](../guide.md) and [more](../../../outside.md).\n",
            encoding="utf-8",
        )
        result = self.assemble()
        self.assertEqual(result.returncode, 1)
        self.assertIn("line 3: the link ../guide.md leads to no file", result.stdout)
        self.assertIn("line 3: the link ../../../outside.md leads to no file", result.stdout)
        self.assertFalse(self.out.exists())

    def release_text(self, *extra):
        target = self.root.parent / "text" / "notes.md"
        result = self.run_script("release-text", "--version", "0.3.0",
                                 "--repository", "Owner/Name", "--out", str(target), *extra)
        return result, target

    def test_release_text_has_full_links_at_the_tag(self):
        (self.root / "docs/guide.md").write_text("# Guide\n", encoding="utf-8")
        self.notes.write_text(
            "# Demo v0.3.0\n\n"
            "Read the [guide](../guide.md#safety), the [list](../../CHANGELOG.md \"all\"),\n"
            "the [folder](../) and [below](#known-problems). [Site](https://example.org/a).\n\n"
            "```bash\necho \"[not a link](../guide.md)\"\n```\n",
            encoding="utf-8",
        )
        result, target = self.release_text()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        text = target.read_text(encoding="utf-8")
        base = "https://github.com/Owner/Name"
        self.assertIn(f"[guide]({base}/blob/v0.3.0/docs/guide.md#safety)", text)
        self.assertIn(f"[list]({base}/blob/v0.3.0/CHANGELOG.md \"all\")", text)
        self.assertIn(f"[folder]({base}/tree/v0.3.0/docs)", text)
        self.assertIn("[below](#known-problems)", text)
        self.assertIn("[Site](https://example.org/a)", text)
        self.assertIn('echo "[not a link](../guide.md)"', text)
        self.assertEqual(text.count("](../"), 1, "only the one inside the code block")
        # The notes in the repository keep their relative links.
        self.assertIn("](../guide.md#safety)", self.notes.read_text(encoding="utf-8"))

    def test_release_text_is_not_written_for_draft_notes(self):
        self.notes.write_text("# Demo v0.3.0\n\nTo be confirmed.\n", encoding="utf-8")
        result, target = self.release_text()
        self.assertEqual(result.returncode, 1)
        self.assertIn("is still a draft", result.stdout)
        self.assertFalse(target.exists())

    def test_release_text_needs_a_repository_name(self):
        target = self.root.parent / "notes.md"
        result = self.run_script("release-text", "--version", "0.3.0",
                                 "--repository", "https://example.org/x", "--out", str(target))
        self.assertEqual(result.returncode, 1)
        self.assertFalse(target.exists())

    def tags(self, version, marked="false", published=""):
        result = self.run_script("image-tags", "--version", version, "--image", "r.example/demo",
                                 "--marked-prerelease", marked, "--published", published)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return result.stdout.split()

    def test_image_tags_of_the_newest_release(self):
        self.assertEqual(
            self.tags("0.3.0", published="v0.2.0\nv0.2.1\nv0.3.0"),
            ["r.example/demo:0.3.0", "r.example/demo:0.3", "r.example/demo:latest"],
        )
        self.assertEqual(len(self.tags("0.3.0")), 3, "the first release of all")

    def test_image_tags_of_a_prerelease_by_name(self):
        self.assertEqual(self.tags("0.3.0-rc1", published="v0.2.1"), ["r.example/demo:0.3.0-rc1"])

    def test_image_tags_of_a_release_marked_as_prerelease_by_hand(self):
        self.assertEqual(self.tags("0.3.0", marked="true", published="v0.2.1"),
                         ["r.example/demo:0.3.0"])

    def test_image_tags_of_an_older_release_published_late(self):
        # 0.2.2 is published after 0.3.0: its minor tag moves, latest does not.
        self.assertEqual(self.tags("0.2.2", published="v0.2.1 v0.2.2 v0.3.0"),
                         ["r.example/demo:0.2.2", "r.example/demo:0.2"])
        # 0.2.1 is published again after 0.2.2 and 0.10.0: only its own tag.
        self.assertEqual(self.tags("0.2.1", published="v0.2.2 v0.10.0 nightly"),
                         ["r.example/demo:0.2.1"])
        # 0.10.0 is newer than 0.9.0, though it sorts lower as text.
        self.assertEqual(len(self.tags("0.10.0", published="v0.9.0 v0.10.0")), 3)

    def test_image_tags_need_true_or_false(self):
        result = self.run_script("image-tags", "--version", "0.3.0", "--image", "i",
                                 "--marked-prerelease", "", "--published", "")
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stdout, "")


class RepositoryListTests(unittest.TestCase):
    """The real list must load, and its kernels must exist in the workspace."""

    def run_script(self, command):
        result = subprocess.run([sys.executable, str(SCRIPT), command],
                                capture_output=True, text=True, check=False)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return json.loads(result.stdout)

    def test_matrix_names_real_packages(self):
        matrix = self.run_script("matrix")["include"]
        self.assertTrue(matrix)
        manifests = {
            path.read_text(encoding="utf-8")
            for path in REPOSITORY.glob("arch/*/Cargo.toml")
        }
        for kernel in matrix:
            self.assertTrue(
                any(f'name = "{kernel["package"]}"' in text for text in manifests),
                kernel["package"],
            )

    def test_containers(self):
        self.assertEqual(self.run_script("containers")["platforms"], "linux/amd64,linux/arm64")

    def test_the_real_list_has_the_orin_archive_and_no_x86_64_kernel(self):
        sys.path.insert(0, str(SCRIPT.parent))
        import release_files  # noqa: E402  (same folder)
        release_list = release_files.load_list(REPOSITORY / "ci/release-files.toml")
        names = release_files.release_file_names(release_list, "0.3.0")
        self.assertIn("smallaios-orin-nx-v0.3.0.zip", names)
        self.assertNotIn("smallaios-x86_64", names)
        for archive in release_list["archives"]:
            self.assertTrue((REPOSITORY / archive["script"]).is_file(), archive["script"])


if __name__ == "__main__":
    unittest.main()
