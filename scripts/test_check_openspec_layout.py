#!/usr/bin/env python3
"""Tests for the openspec layout check."""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import pathlib
import subprocess
import sys
import tempfile
import unittest

CHECK = pathlib.Path(__file__).resolve().parent / "check_openspec_layout.py"
SPEC = "# demo Specification\n\n## Purpose\n{}\n\n## Requirements\n\n### Requirement: Demo\n"


class LayoutTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="openspec-layout-test-")
        self.addCleanup(temporary.cleanup)
        self.root = pathlib.Path(temporary.name) / "openspec"
        self.spec = self.root / "specs/demo/spec.md"
        self.spec.parent.mkdir(parents=True)
        (self.root / "changes").mkdir()
        (self.root / "config.yaml").write_text("schema: spec-driven\n", encoding="utf-8")
        self.write_purpose("Defines the demo.")

    def write_purpose(self, text):
        self.spec.write_text(SPEC.format(text), encoding="utf-8")

    def assert_result(self, code, message):
        result = subprocess.run(
            [sys.executable, str(CHECK), str(self.root)],
            capture_output=True, text=True, check=False,
        )
        self.assertEqual(result.returncode, code, result.stdout + result.stderr)
        self.assertIn(message, result.stdout + result.stderr)

    def test_clean_layout_passes(self):
        self.assert_result(0, "1 main specs have a Purpose")

    def test_extra_directory_fails(self):
        (self.root / "smallaios-kernel").mkdir()
        self.assert_result(1, "not read by the openspec CLI")

    def test_extra_file_fails(self):
        (self.root / "notes.md").write_text("x", encoding="utf-8")
        self.assert_result(1, "not read by the openspec CLI")

    def test_roadmap_file_is_allowed(self):
        (self.root / "roadmap.toml").write_text("", encoding="utf-8")
        self.assert_result(0, "1 main specs have a Purpose")

    def test_missing_specs_directory_fails(self):
        self.spec.unlink()
        self.spec.parent.rmdir()
        (self.root / "specs").rmdir()
        self.assert_result(1, "missing")

    def test_no_specs_fails(self):
        self.spec.unlink()
        self.spec.parent.rmdir()
        self.assert_result(1, "holds no specs")

    def test_directory_without_spec_fails(self):
        (self.root / "specs/empty").mkdir()
        self.assert_result(1, "expected a directory with a spec.md")

    def test_archive_placeholder_fails(self):
        self.write_purpose("TBD - created by archiving change demo-v1. Update Purpose after archive.")
        self.assert_result(1, "still a placeholder")

    def test_short_placeholder_fails(self):
        self.write_purpose("\nTBD")
        self.assert_result(1, "still a placeholder")

    def test_empty_purpose_fails(self):
        self.write_purpose("")
        self.assert_result(1, "has no Purpose")

    def test_missing_purpose_fails(self):
        self.spec.write_text("# demo\n\n## Requirements\n", encoding="utf-8")
        self.assert_result(1, "has no Purpose")

    def test_purpose_may_mention_tbd(self):
        self.write_purpose("Lists open points, each marked TBD until decided.")
        self.assert_result(0, "OK")


if __name__ == "__main__":
    unittest.main()
