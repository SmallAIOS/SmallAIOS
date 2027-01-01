#!/usr/bin/env python3
"""Tests for the TLA+ runner: results and lists it must accept and reject.

The first part needs no tools. The second part runs two tiny models (one
whose invariant holds, one whose invariant is broken on purpose) through
the real TLC; it is skipped unless TLA2TOOLS names the jar and `java` is
installed. With REQUIRE_TLC=1, as in the CI job, skipping is a failure.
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
import tla_verify  # noqa: E402

SCRIPT = pathlib.Path(__file__).resolve().parent / "tla_verify.py"

MODEL = """---- MODULE {name} ----
EXTENDS Naturals
VARIABLE x
Init == x = 0
Next == x' = IF x < 3 THEN x + 1 ELSE x
Small == x <= {bound}
====
"""
CFG = "INIT Init\nNEXT Next\nINVARIANT Small\n"
LISTS = """[tla]
models = [{models}]
{extra}
"""


class JudgeTests(unittest.TestCase):
    def test_pass(self):
        self.assertEqual(tla_verify.judge(0, "x\n" + tla_verify.SUCCESS + "\n", False)[0],
                         "verified")

    def test_violation(self):
        self.assertEqual(tla_verify.judge(12, "Error: Invariant Small is violated.", False)[0],
                         "failed")

    def test_time_limit_is_not_a_pass(self):
        self.assertEqual(tla_verify.judge(None, "", True)[0], "not verified")
        self.assertEqual(tla_verify.judge(None, tla_verify.SUCCESS, True)[0], "not verified")

    def test_status_zero_without_the_sentence_is_not_a_pass(self):
        self.assertEqual(tla_verify.judge(0, "", False)[0], "failed")

    def test_sentence_with_a_bad_status_is_not_a_pass(self):
        self.assertEqual(tla_verify.judge(1, tla_verify.SUCCESS, False)[0], "failed")

    def test_must_fail(self):
        self.assertTrue(tla_verify.judge_must_fail(12, False)[0])
        self.assertFalse(tla_verify.judge_must_fail(0, False)[0])
        self.assertFalse(tla_verify.judge_must_fail(1, False)[0])
        self.assertFalse(tla_verify.judge_must_fail(None, True)[0])


class Repository(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="tla-verify-test-")
        self.addCleanup(temporary.cleanup)
        self.root = pathlib.Path(temporary.name)
        (self.root / "formal/tla").mkdir(parents=True)
        self.model("Good", 3)
        self.lists('"Good"')

    def model(self, name, bound, cfg=True):
        directory = self.root / "formal/tla"
        (directory / f"{name}.tla").write_text(MODEL.format(name=name, bound=bound),
                                               encoding="utf-8")
        if cfg:
            (directory / f"{name}.cfg").write_text(CFG, encoding="utf-8")

    def lists(self, models, extra=""):
        (self.root / "formal/models.toml").write_text(
            LISTS.format(models=models, extra=extra), encoding="utf-8")


class ListTests(Repository):
    def assert_bad(self, text):
        with self.assertRaises(tla_verify.ListError) as caught:
            tla_verify.load_lists(self.root)
        self.assertIn(text, str(caught.exception))

    def test_good_lists(self):
        self.model("Other", 3, cfg=False)
        self.lists('"Good"', '[tla.not_run]\nOther = "no .cfg file"\n')
        models, must_fail, not_run = tla_verify.load_lists(self.root)
        self.assertEqual((models, must_fail, list(not_run)), (["Good"], [], ["Other"]))

    def test_model_on_no_list(self):
        self.model("Good_TTrace_1798720806", 3, cfg=False)
        self.assertEqual(tla_verify.load_lists(self.root)[0], ["Good"])
        self.model("Forgotten", 3)
        self.assert_bad("on no list in formal/models.toml: Forgotten")

    def test_listed_model_without_files(self):
        self.lists('"Good", "Gone"')
        self.assert_bad("Gone.tla is missing")
        self.model("Gone", 3, cfg=False)
        self.assert_bad("Gone.cfg is missing")

    def test_model_listed_twice(self):
        self.lists('"Good", "Good"')
        self.assert_bad("listed twice")

    def test_model_both_run_and_not_run(self):
        self.lists('"Good"', '[tla.not_run]\nGood = "why"\n')
        self.assert_bad("both run and not run")

    def test_not_run_needs_a_reason_and_a_file(self):
        self.lists('"Good"', '[tla.not_run]\nNowhere = "why"\n')
        self.assert_bad("no such file")
        self.model("Other", 3)
        self.lists('"Good"', '[tla.not_run]\nOther = " "\n')
        self.assert_bad("needs a reason")

    def test_empty_or_missing_list(self):
        self.lists("")
        self.assert_bad("empty")
        (self.root / "formal/models.toml").unlink()
        self.assert_bad("cannot read")

    def test_must_fail_needs_its_files(self):
        self.lists('"Good"', '[[tla.must_fail]]\nmodel = "Good"\nconfig = "GoodBroken"\n')
        self.assert_bad("file missing")

    def test_missing_jar_is_not_a_pass(self):
        result = subprocess.run(
            [sys.executable, str(SCRIPT), "--root", str(self.root), "--jar", "/nonexistent.jar"],
            capture_output=True, text=True, check=False,
        )
        self.assertEqual(result.returncode, 2, result.stdout)
        self.assertIn("FAIL", result.stdout)


class RealTlcTests(Repository):
    """The whole script against the real tool."""

    def setUp(self):
        super().setUp()
        self.jar = os.environ.get("TLA2TOOLS", "")
        if shutil.which("java") is None or not pathlib.Path(self.jar).is_file():
            if os.environ.get("REQUIRE_TLC") == "1":
                self.fail("java or $TLA2TOOLS is missing, and REQUIRE_TLC=1 forbids skipping")
            self.skipTest("java or $TLA2TOOLS is missing")

    def assert_run(self, code, *texts, extra_args=()):
        result = subprocess.run(
            [sys.executable, str(SCRIPT), "--root", str(self.root), "--jar", self.jar,
             "--workers", "1", "--heap", "512m", *extra_args],
            capture_output=True, text=True, check=False,
        )
        output = result.stdout + result.stderr
        self.assertEqual(result.returncode, code, output)
        for text in texts:
            self.assertIn(text, output)

    def test_good_model_passes(self):
        self.assert_run(0, "Verified (1 of 1): Good", "All 1 TLA+ models verified.")

    def test_broken_invariant_fails(self):
        self.model("Broken", 2)
        self.lists('"Good", "Broken"')
        self.assert_run(1, "Invariant Small is violated", "Failed (1): Broken",
                        "Verified (1 of 2): Good")
        left = [path.name for path in (self.root / "formal/tla").iterdir()
                if "TTrace" in path.name]
        self.assertEqual(left, [], "TLC left trace files beside the models")

    def test_must_fail_configuration(self):
        (self.root / "formal/tla/GoodTight.cfg").write_text(CFG, encoding="utf-8")
        entry = '[[tla.must_fail]]\nmodel = "{}"\nconfig = "GoodTight"\n'
        # The configuration checks an invariant that holds: it must fail, but does not.
        self.lists('"Good"', entry.format("Good"))
        self.assert_run(1, "GoodTight (must fail): FAIL")
        # The same configuration with a model that breaks the invariant.
        self.model("Broken", 2, cfg=False)
        self.lists('"Good"', entry.format("Broken") + '[tla.not_run]\nBroken = "test"\n')
        self.assert_run(0, "GoodTight (must fail): OK")

    def test_time_limit_is_not_verified(self):
        endless = MODEL.format(name="Endless", bound=0).replace(
            "IF x < 3 THEN x + 1 ELSE x", "x + 1").replace("x <= 0", "x >= 0")
        (self.root / "formal/tla/Endless.tla").write_text(endless, encoding="utf-8")
        (self.root / "formal/tla/Endless.cfg").write_text(CFG, encoding="utf-8")
        self.lists('"Endless", "Good"')
        self.assert_run(1, "Endless: not verified (time limit reached)",
                        "Not verified, time limit (1): Endless", "Verified (1 of 2): Good",
                        extra_args=("--time-limit", "8"))

    def test_syntax_error_fails(self):
        (self.root / "formal/tla/Good.tla").write_text("---- MODULE Good ----\nInit == \n====\n",
                                                       encoding="utf-8")
        self.assert_run(1, "Failed (1): Good")


if __name__ == "__main__":
    unittest.main()
