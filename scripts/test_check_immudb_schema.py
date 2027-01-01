#!/usr/bin/env python3
"""Deterministic offline tests for the immudb schema drift gate."""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import os
import pathlib
import subprocess
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
CHECK = ROOT / "scripts/check-immudb-schema.sh"
PIN = "f07d3ac01c068e3d6e760afaaf1f1db20b36d0bc  # tag: v1.11.0\n"


class SchemaPinTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="immudb-schema-test-")
        self.addCleanup(self.temporary.cleanup)
        self.directory = pathlib.Path(self.temporary.name)
        self.pin = self.directory / "pin"
        self.schema = self.directory / "schema.proto"
        self.upstream = self.directory / "upstream.proto"
        self.pin.write_text(PIN, encoding="utf-8")
        reference = (ROOT / "audit-export/vendor/schema.proto").read_bytes()
        self.schema.write_bytes(reference)
        self.upstream.write_bytes(reference)

    def check(self):
        return subprocess.run(
            ["bash", str(CHECK), "--pin-file", str(self.pin),
             "--schema-file", str(self.schema), "--upstream-file", str(self.upstream)],
            capture_output=True, text=True, check=False,
        )

    def test_exact_snapshot_passes(self):
        result = self.check()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("exact match", result.stdout)

    def test_changed_field_fails(self):
        original = self.schema.read_text(encoding="utf-8")
        changed = original.replace("bytes publicKey = 1;", "bytes publicKey = 19;", 1)
        self.assertNotEqual(changed, original)
        self.schema.write_text(changed, encoding="utf-8")
        result = self.check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("differs from commit", result.stderr)

    def test_local_banner_or_line_ending_change_fails(self):
        original = self.schema.read_bytes()
        for changed in (b"// Local provenance banner\n" + original,
                        original.replace(b"\n", b"\r\n")):
            with self.subTest(change=changed[:40]):
                self.schema.write_bytes(changed)
                self.assertNotEqual(self.check().returncode, 0)

    def test_malformed_or_multiple_pins_fail(self):
        for invalid in ("main\n", "v1.11.0\n", PIN + PIN,
                        PIN.replace("f07d3", "F07D3"),
                        PIN.replace("  #", " #"),
                        "../schema.proto  # tag: v1.11.0\n", "# no pin\n"):
            with self.subTest(pin=invalid):
                self.pin.write_text(invalid, encoding="utf-8")
                result = self.check()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("expected one full lowercase commit SHA", result.stderr)

    def test_empty_or_missing_upstream_fails(self):
        self.upstream.write_bytes(b"")
        self.assertNotEqual(self.check().returncode, 0)
        self.upstream.unlink()
        self.assertNotEqual(self.check().returncode, 0)

    def test_missing_pin_file_fails(self):
        self.pin.unlink()
        result = self.check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("pin file missing", result.stderr)

    def test_unavailable_commit_is_not_accepted_as_empty_content(self):
        # Simulate curl's HTTP-failure exit without contacting a real endpoint.
        # This exercises the default network-backed branch, not offline mode.
        self.pin.write_text("0" * 40 + "  # tag: v1.11.0\n", encoding="utf-8")
        fake_curl = self.directory / "curl"
        fake_curl.write_text("#!/bin/sh\nexit 22\n", encoding="utf-8")
        fake_curl.chmod(0o700)
        environment = dict(os.environ)
        environment["PATH"] = str(self.directory) + os.pathsep + environment["PATH"]
        result = subprocess.run(
            ["bash", str(CHECK), "--pin-file", str(self.pin),
             "--schema-file", str(self.schema)],
            capture_output=True, text=True, check=False, env=environment,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("cannot retrieve schema at pinned commit", result.stderr)


if __name__ == "__main__":
    unittest.main()
