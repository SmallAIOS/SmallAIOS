#!/usr/bin/env python3
"""Tests for the judge of the API check: reports it must accept and reject."""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import os
import pathlib
import subprocess
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import judge_semver_report as judge_module  # noqa: E402

JUDGE = pathlib.Path(__file__).resolve().parent / "judge_semver_report.py"
CRATES = ["smallaios-kernel", "smallaios-posix"]


def crate_block(crate, summary, failure=""):
    return (
        f"    Building {crate} v0.2.1 (current)\n"
        f"       Built [   4.211s] (current)\n"
        f"    Checking {crate} v0.2.1 -> v0.2.1 (no change; assume minor)\n"
        f"     Checked [   0.009s] 208 checks: 208 pass, 71 skip\n"
        f"{failure}"
        f"     Summary {summary}\n"
        f"    Finished [   8.903s] {crate}\n"
    )


CLEAN = "no semver update required"
MAJOR = "semver requires new major version: 1 major and 0 minor checks failed"
MINOR = "semver requires new minor version: 0 major and 1 minor checks failed"
FAILURE = (
    "\n--- failure pub_module_level_const_missing: pub module-level const is missing ---\n"
    "\nDescription:\nA public const is missing or renamed\n"
    "\nFailed in:\n  DEFAULT_STACK_SIZE in file posix/src/pthread.rs:39\n\n"
)
GOOD = crate_block("smallaios-kernel", CLEAN) + crate_block("smallaios-posix", CLEAN)
BREAKING = crate_block("smallaios-kernel", CLEAN) + crate_block("smallaios-posix", MAJOR, FAILURE)
ADDITION = crate_block("smallaios-kernel", CLEAN) + crate_block("smallaios-posix", MINOR)
# What the tool prints when a crate does not compile: the crate has no block.
COMPILE_ERROR = (
    "error: running cargo-doc on crate 'smallaios-posix' failed with output:\n-----\n"
    "error[E0063]: missing field `input_shapes` in initializer of `Session`\n-----\n\n"
    "error: failed to build rustdoc for crate smallaios-posix v0.2.1\n"
    + crate_block("smallaios-kernel", CLEAN)
    + "error: aborting due to failure to build rustdoc for crate smallaios-posix v0.2.1\n"
)


class JudgeTests(unittest.TestCase):
    def judge(self, report, exit_code, title, crates=CRATES):
        return judge_module.judge(report, exit_code, title, crates)

    def assert_verdict(self, report, exit_code, title, accepted, *texts, crates=CRATES):
        got, messages = self.judge(report, exit_code, title, crates)
        joined = "\n".join(messages)
        self.assertEqual(got, accepted, joined)
        for text in texts:
            self.assertIn(text, joined)

    def test_clean_report_passes(self):
        self.assert_verdict(GOOD, 0, "fix: tidy", True, "No API change")

    def test_breaking_change_without_mark_fails(self):
        self.assert_verdict(BREAKING, 100, "feat: rename a constant", False, "BREAKING CHANGE in smallaios-posix")

    def test_breaking_change_with_mark_passes(self):
        self.assert_verdict(BREAKING, 100, "feat!: rename a constant", True, "accepted")
        self.assert_verdict(BREAKING, 100, "fix(posix)!: rename a constant", True, "accepted")

    def test_mark_must_be_in_front_of_the_colon(self):
        for title in ("feat: rename a constant!", "feat: wow! new: thing", "!feat: x",
                      "feat !: x", "Rename! everything", "feat(posix): a!: b"):
            self.assert_verdict(BREAKING, 100, title, False, "rejected")

    def test_compile_error_fails_with_and_without_mark(self):
        for title in ("feat: x", "feat!: x"):
            self.assert_verdict(COMPILE_ERROR, 101, title, False, "TOOL FAILED")

    def test_compile_error_in_front_of_a_breaking_change_is_a_tool_failure(self):
        report = COMPILE_ERROR.replace(CLEAN, MAJOR)
        self.assert_verdict(report, 101, "feat!: x", False, "TOOL FAILED")

    def test_missing_crate_is_a_tool_failure(self):
        self.assert_verdict(crate_block("smallaios-kernel", CLEAN), 0, "feat!: x", False,
                            "no result for: smallaios-posix")

    def test_empty_report_is_a_tool_failure(self):
        self.assert_verdict("", 0, "feat!: x", False, "TOOL FAILED")
        self.assert_verdict("", 127, "feat!: x", False, "TOOL FAILED")

    def test_summary_without_finished_line_does_not_count(self):
        report = GOOD.replace("    Finished [   8.903s] smallaios-posix\n", "")
        self.assert_verdict(report, 0, "fix: x", False, "no result for: smallaios-posix")

    def test_unknown_summary_is_a_tool_failure(self):
        report = crate_block("smallaios-kernel", CLEAN) + crate_block("smallaios-posix", "something new")
        self.assert_verdict(report, 0, "fix: x", False, "does not know")

    def test_exit_code_and_summaries_must_agree(self):
        self.assert_verdict(GOOD, 1, "feat!: x", False, "every summary is clean")
        self.assert_verdict(BREAKING, 0, "feat!: x", False, "exit code 0")

    def test_addition_is_accepted_with_any_title(self):
        for title in ("fix: x", "chore: bump", "feat(posix): x", "fix!: x"):
            self.assert_verdict(ADDITION, 100, title, True, "API ADDITION in smallaios-posix",
                                "accepted")

    def test_addition_does_not_hide_a_breaking_change(self):
        both = ADDITION + crate_block("smallaios-net", MAJOR)
        self.assert_verdict(both, 100, "feat: x", False, "BREAKING CHANGE in smallaios-net",
                            crates=CRATES + ["smallaios-net"])

    def test_colours_are_ignored(self):
        coloured = GOOD.replace("     Summary", "     \x1b[1m\x1b[32mSummary\x1b[0m")
        self.assert_verdict(coloured, 0, "fix: x", True, "No API change")


class CommandLineTests(unittest.TestCase):
    def run_judge(self, report, exit_code, title):
        with tempfile.TemporaryDirectory(prefix="semver-judge-test-") as temporary:
            path = pathlib.Path(temporary) / "report.txt"
            path.write_text(report, encoding="utf-8")
            marker = pathlib.Path(temporary) / "ran"
            env = dict(os.environ, PR_TITLE=title.replace("MARKER", str(marker)))
            result = subprocess.run(
                [sys.executable, str(JUDGE), "--report", str(path),
                 "--exit-code", str(exit_code), *CRATES],
                capture_output=True, text=True, check=False, env=env,
            )
            return result, marker.exists()

    def test_title_from_environment(self):
        result, _ = self.run_judge(BREAKING, 100, "feat!: rename")
        self.assertEqual(result.returncode, 0, result.stdout)
        result, _ = self.run_judge(BREAKING, 100, "feat: rename")
        self.assertEqual(result.returncode, 1, result.stdout)

    def test_title_with_a_command_is_only_printed(self):
        title = "feat!: x $(touch MARKER) `touch MARKER`; touch MARKER"
        result, ran = self.run_judge(GOOD, 0, title)
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertFalse(ran, "the title was run as a command")
        self.assertIn("$(touch", result.stdout)

    def test_missing_report_fails(self):
        result = subprocess.run(
            [sys.executable, str(JUDGE), "--report", "/nonexistent/report.txt",
             "--exit-code", "0", "--title", "feat!: x", *CRATES],
            capture_output=True, text=True, check=False,
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("TOOL FAILED", result.stdout)


if __name__ == "__main__":
    unittest.main()
