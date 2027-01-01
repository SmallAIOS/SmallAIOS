#!/usr/bin/env python3
"""Tests for the SPIN runner: outputs it must accept and must reject.

The first part judges recorded verifier output and needs no tools. The
second part runs four small models (a pass, an error, an unfinished search
and a broken model) through the real `spin`; it is skipped when `spin` is
not installed, unless REQUIRE_SPIN=1 is set, as it is in the CI job.
"""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import spin_verify  # noqa: E402

SCRIPT = pathlib.Path(__file__).resolve().parent / "spin_verify.py"

# Recorded from Spin 6.5.4 on the models of this repository, shortened.
PASS_OUTPUT = """
(Spin Version 6.5.4 -- 19 December 2026)
State-vector 52 byte, depth reached 57, errors: 0
      120 states, stored
"""
ERROR_OUTPUT = """pan:1: assertion violated (result_id==id) (at depth 38)
pan: wrote InferencePipeline.pml.trail
Warning: Search not completed
State-vector 80 byte, depth reached 57, errors: 1
"""
CYCLE_OUTPUT = """pan: ltl formula no_starvation_0
pan:1: acceptance cycle (at depth 40)
Warning: Search not completed
State-vector 64 byte, depth reached 87, errors: 1
"""
MEMORY_OUTPUT = """pan: reached -DMEMLIM bound
Warning: Search not completed
State-vector 216 byte, depth reached 245, errors: 0
"""
BROKEN_OUTPUT = "error: proctype 'attacker_b' state 86, inherits 2 'else' stmnts\n"


class JudgeTests(unittest.TestCase):
    def test_pass(self):
        self.assertEqual(spin_verify.judge(True, True, 0, PASS_OUTPUT, False)[0], "verified")

    def test_error_with_exit_status_zero(self):
        # The old job printed "OK" for these two, because the status is 0.
        self.assertEqual(spin_verify.judge(True, True, 0, ERROR_OUTPUT, False)[0], "error")
        self.assertEqual(spin_verify.judge(True, True, 0, CYCLE_OUTPUT, False)[0], "error")

    def test_unfinished_search(self):
        self.assertEqual(spin_verify.judge(True, True, 0, MEMORY_OUTPUT, False)[0], "unfinished")

    def test_time_limit(self):
        self.assertEqual(spin_verify.judge(True, True, None, "", True)[0], "unfinished")
        # Even if the part that was searched had no error.
        self.assertEqual(spin_verify.judge(True, True, None, PASS_OUTPUT, True)[0], "unfinished")

    def test_broken_models(self):
        self.assertEqual(spin_verify.judge(False, False, None, "", False)[0], "broken")
        self.assertEqual(spin_verify.judge(True, False, None, "", False)[0], "broken")
        self.assertEqual(spin_verify.judge(True, True, 1, BROKEN_OUTPUT, False)[0], "broken")

    def test_no_result_line_is_not_a_pass(self):
        self.assertEqual(spin_verify.judge(True, True, 0, "", False)[0], "broken")
        self.assertEqual(spin_verify.judge(True, True, 0, "pan: done\n", False)[0], "broken")

    def test_last_errors_line_counts(self):
        output = "errors: 0\n" + ERROR_OUTPUT
        self.assertEqual(spin_verify.judge(True, True, 0, output, False)[0], "error")


class CompareTests(unittest.TestCase):
    RESULTS = {
        "good": ("verified", "errors: 0, search completed"),
        "bad": ("error", "errors: 1"),
        "big": ("unfinished", "search not completed"),
    }
    KNOWN = {"bad": "error", "big": "unfinished"}

    def test_run_and_list_agree(self):
        self.assertEqual(spin_verify.compare(self.RESULTS, self.KNOWN), [])

    def test_entry_too_few(self):
        problems = spin_verify.compare(self.RESULTS, {"bad": "error"})
        self.assertEqual(len(problems), 1)
        self.assertIn("big: unfinished", problems[0])
        self.assertIn("not in", problems[0])

    def test_entry_too_many(self):
        problems = spin_verify.compare(self.RESULTS, dict(self.KNOWN, gone="error"))
        self.assertEqual(len(problems), 1)
        self.assertIn("gone: listed", problems[0])

    def test_listed_model_passes_again(self):
        problems = spin_verify.compare(self.RESULTS, dict(self.KNOWN, good="error"))
        self.assertEqual(len(problems), 1)
        self.assertIn("good: passes now", problems[0])

    def test_listed_model_fails_in_another_way(self):
        problems = spin_verify.compare(self.RESULTS, {"bad": "unfinished", "big": "unfinished"})
        self.assertEqual(len(problems), 1)
        self.assertIn("the list says 'unfinished', the run says 'error'", problems[0])

    def test_new_failure_without_any_list(self):
        self.assertEqual(len(spin_verify.compare(self.RESULTS, {})), 2)


class ListTests(unittest.TestCase):
    def load(self, text):
        with tempfile.TemporaryDirectory(prefix="spin-list-test-") as temporary:
            path = pathlib.Path(temporary) / "known-failures.toml"
            path.write_text(text, encoding="utf-8")
            return spin_verify.load_known(path)

    def test_good_list(self):
        known = self.load('[[spin]]\nmodel = "a"\nresult = "error"\nreason = "r"\nchange = "c"\n')
        self.assertEqual(known, {"a": "error"})

    def test_empty_list(self):
        self.assertEqual(self.load("# nothing\n"), {})

    def test_bad_lists(self):
        for text in (
            '[[spin]]\nmodel = "a"\nresult = "verified"\nreason = "r"\nchange = "c"\n',
            '[[spin]]\nmodel = "a"\nresult = "error"\nchange = "c"\n',
            '[[spin]]\nmodel = "a"\nresult = "error"\nreason = "r"\nchange = " "\n',
            '[[spin]]\nresult = "error"\nreason = "r"\nchange = "c"\n',
            '[[spin]]\nmodel = "a"\nresult = "error"\nreason = "r"\nchange = "c"\n' * 2,
            "[[spin]\n",
        ):
            with self.assertRaises(spin_verify.ListError, msg=text):
                self.load(text)

    def test_missing_list(self):
        with self.assertRaises(spin_verify.ListError):
            spin_verify.load_known(pathlib.Path("/nonexistent/known-failures.toml"))


MODELS = {
    "passes": "active proctype P() { byte x = 0; x = 1; assert(x == 1) }\n",
    "finds_error": "active proctype P() { byte x = 0; x = 1; assert(x == 2) }\n",
    # 2^32 states, and every variable is read, so none is optimised away.
    "too_big": "byte a, b, c, d;\n"
               "active proctype P() {\n"
               "    do :: a++ :: b++ :: c++ :: d++ :: assert(a + b + c + d >= 0) od\n"
               "}\n",
    "broken": "active proctype P() { byte x = ; }\n",
}
ENTRY = '[[spin]]\nmodel = "{}"\nresult = "{}"\nreason = "test"\nchange = "none"\n'
KNOWN = {"finds_error": "error", "too_big": "unfinished", "broken": "broken"}


class RealSpinTests(unittest.TestCase):
    """The whole script against the real tool."""

    def setUp(self):
        if shutil.which("spin") is None:
            if os.environ.get("REQUIRE_SPIN") == "1":
                self.fail("spin is not installed, and REQUIRE_SPIN=1 forbids skipping")
            self.skipTest("spin is not installed")
        temporary = tempfile.TemporaryDirectory(prefix="spin-verify-test-")
        self.addCleanup(temporary.cleanup)
        self.root = pathlib.Path(temporary.name)
        (self.root / "formal/spin").mkdir(parents=True)
        (self.root / "formal/models.toml").write_text(
            '[spin]\nfolders = ["formal/spin"]\n', encoding="utf-8")
        for name, text in MODELS.items():
            (self.root / "formal/spin" / f"{name}.pml").write_text(text, encoding="utf-8")
        self.write_known(KNOWN)

    def write_known(self, known):
        (self.root / "formal/known-failures.toml").write_text(
            "".join(ENTRY.format(model, result) for model, result in known.items()),
            encoding="utf-8")

    def run_script(self):
        return subprocess.run(
            [sys.executable, str(SCRIPT), "--root", str(self.root),
             "--memory-mb", "256", "--time-limit", "120"],
            capture_output=True, text=True, check=False,
        )

    def assert_run(self, code, *texts):
        result = self.run_script()
        output = result.stdout + result.stderr
        self.assertEqual(result.returncode, code, output)
        for text in texts:
            self.assertIn(text, output)

    def test_one_verified_and_three_known_failing(self):
        self.assert_run(
            0, "Verified (1): passes",
            "Not verified (3): broken [broken], finds_error [error], too_big [unfinished]")

    def test_entry_too_few(self):
        for missing in KNOWN:
            self.write_known({m: r for m, r in KNOWN.items() if m != missing})
            self.assert_run(1, f"{missing}: {KNOWN[missing]}", "is not in formal/known-failures.toml")

    def test_entry_too_many(self):
        self.write_known(dict(KNOWN, passes="error"))
        self.assert_run(1, "passes: passes now")
        self.write_known(dict(KNOWN, no_such_model="error"))
        self.assert_run(1, "no_such_model: listed")

    def test_wrong_kind_of_failure(self):
        self.write_known(dict(KNOWN, finds_error="unfinished"))
        self.assert_run(1, "the list says 'unfinished', the run says 'error'")

    def test_repaired_model_must_leave_the_list(self):
        (self.root / "formal/spin/finds_error.pml").write_text(MODELS["passes"], encoding="utf-8")
        self.assert_run(1, "finds_error: passes now")

    def test_no_models_is_not_a_pass(self):
        for path in (self.root / "formal/spin").glob("*.pml"):
            path.unlink()
        self.write_known({})
        self.assert_run(2, "no models found")


if __name__ == "__main__":
    unittest.main()
