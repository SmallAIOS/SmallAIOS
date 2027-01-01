#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Tests of run_one_test.sh with a pretend cargo."""

import os
import pathlib
import subprocess
import tempfile
import unittest

HERE = pathlib.Path(__file__).resolve().parent
REST = "0 ignored; 0 measured; 1045 filtered out; finished in 0.00s"


def run(output, status=0):
    with tempfile.TemporaryDirectory() as directory:
        cargo = pathlib.Path(directory, "cargo")
        cargo.write_text(f"#!/bin/sh\necho \"args: $*\"\ncat <<'END'\n{output}\nEND\nexit {status}\n")
        cargo.chmod(0o755)
        environment = dict(os.environ, PATH=f"{directory}:{os.environ['PATH']}")
        return subprocess.run(
            [HERE / "run_one_test.sh", "a::name", "-p", "crate", "--lib"],
            env=environment, capture_output=True, text=True, check=False,
        )


class RunOneTest(unittest.TestCase):
    def test_one_passed_test_is_a_success(self):
        done = run(f"test result: ok. 1 passed; 0 failed; {REST}")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn("args: test -p crate --lib -- --ignored --exact --nocapture a::name", done.stdout)

    def test_no_test_with_the_name_fails(self):
        done = run(f"test result: ok. 0 passed; 0 failed; {REST}")
        self.assertEqual(done.returncode, 1)
        self.assertIn("expected one passed test named a::name", done.stderr)

    def test_other_numbers_of_tests_fail(self):
        one = f"test result: ok. 1 passed; 0 failed; {REST}"
        for output in ["", f"test result: ok. 11 passed; 0 failed; {REST}", f"{one}\n{one}"]:
            with self.subTest(output):
                self.assertEqual(run(output).returncode, 1)

    def test_the_exit_code_of_cargo_counts(self):
        self.assertEqual(run(f"test result: ok. 1 passed; 0 failed; {REST}", 101).returncode, 101)


if __name__ == "__main__":
    unittest.main()
