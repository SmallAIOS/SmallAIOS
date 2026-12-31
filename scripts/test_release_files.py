#!/usr/bin/env python3
"""Tests for the release file list and its check."""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import hashlib
import json
import pathlib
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
target = "a-unknown-none"
package = "pkg-a"
rustflags = "-D warnings"

[[kernel]]
name = "kernel-b"
target = "b-unknown-none"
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
FILES = {"kernel-a": b"\x7fELF a", "kernel-b": b"\x7fELF b", "LICENSES.md": b"# Licences\n"}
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
        self.manifest = self.root / "Cargo.toml"
        self.manifest.write_text('[workspace.package]\nversion = "0.3.0"\n', encoding="utf-8")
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
            {"name": "kernel-a", "target": "a-unknown-none", "package": "pkg-a",
             "rustflags": "-D warnings"},
            {"name": "kernel-b", "target": "b-unknown-none", "package": "pkg-b",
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
        self.assert_bad_list(LIST.replace('target = "a-unknown-none"\n', ""),
                             "has no `target`")

    def test_list_without_test_results_is_rejected(self):
        self.assert_bad_list(LIST.split("[[test_result]]")[0], "names no test result")

    def test_write_test_result_is_accepted_by_the_check(self):
        log = self.root / "run.log"
        log.write_text(
            "running 3 tests\n"
            "[test-matrix] group 'default': OK — 7320 tests executed (floor 5000)\n",
            encoding="utf-8",
        )
        for name in RESULTS:
            (self.artifacts / name / name).unlink()
            result = self.run_script("test-result", "--name", name, "--commit", COMMIT,
                                     "--log", str(log), "--out", str(self.artifacts / name))
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        text = (self.artifacts / RESULTS[0] / RESULTS[0]).read_text(encoding="utf-8")
        self.assertIn("7320 tests executed", text)
        self.assertEqual(self.assemble().returncode, 0)

    def test_write_test_result_needs_a_test_run_in_the_log(self):
        log = self.root / "run.log"
        log.write_text("nothing ran\n", encoding="utf-8")
        result = self.run_script("test-result", "--name", "r.txt", "--commit", COMMIT,
                                 "--log", str(log), "--out", str(self.root))
        self.assertEqual(result.returncode, 1)
        self.assertFalse((self.root / "r.txt").exists())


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


if __name__ == "__main__":
    unittest.main()
