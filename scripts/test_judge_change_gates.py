#!/usr/bin/env python3
"""Tests for the judge of "Change Gates": results it must accept and reject."""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import json
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import ci_workflow  # noqa: E402
import judge_change_gates as gates  # noqa: E402

SCRIPT = pathlib.Path(__file__).resolve().parent / "judge_change_gates.py"
REAL = pathlib.Path(__file__).resolve().parents[1] / ".github/workflows/ci.yml"

WORKFLOW = """name: demo
on:
  push:
    branches: [main, develop]
jobs:
  build:
    name: Build
    runs-on: ubuntu-latest
    steps:
      - run: make
  test:
    name: Unit Tests
    needs: build
    runs-on: ubuntu-latest
    steps:
      - run: make test
  title:
    name: Title Check
    if: github.event_name == 'pull_request'
    runs-on: ubuntu-latest
    steps:
      - run: echo title
  report:
    name: Report
    needs: title
    runs-on: ubuntu-latest
    steps:
      - run: echo report
  sonar:
    name: Analysis
    if: github.event_name == 'pull_request' || github.ref == 'refs/heads/main' || github.ref == 'refs/heads/develop'
    runs-on: ubuntu-latest
    steps:
      - run: echo sonar
  macos:
    name: Unit Tests (arch-apple)
    runs-on: macos-latest
    steps:
      - run: make test
  change-gates:
    name: Change Gates
    if: always() && (github.event_name == 'pull_request' || github.event_name == 'push')
    needs:
      - build
      - test
      - title
      - report
      - sonar
    runs-on: ubuntu-latest
    steps:
      - run: python3 scripts/judge_change_gates.py
"""
PR = ("pull_request", "refs/pull/7/merge")
PUSH = ("push", "refs/heads/develop")
ALL = ("build", "test", "title", "report", "sonar")


def needs(**changed):
    results = {job: "success" for job in ALL}
    results.update(changed)
    return json.dumps({job: {"result": result, "outputs": {}} for job, result in results.items()})


class JudgeTests(unittest.TestCase):
    def assert_verdict(self, needs_json, event, passed, *texts, workflow=WORKFLOW):
        got, lines = gates.judge(workflow, needs_json, *event)
        joined = "\n".join(lines)
        self.assertEqual(got, passed, joined)
        for text in texts:
            self.assertIn(text, joined)

    def test_all_green(self):
        self.assert_verdict(needs(), PR, True, "All 5 mandatory jobs passed.")

    def test_one_failure_names_the_job(self):
        self.assert_verdict(needs(test="failure"), PR, False, "FAIL  test (Unit Tests): failure",
                            "1 of 5 mandatory jobs did not pass: test")

    def test_cancelled_fails(self):
        self.assert_verdict(needs(build="cancelled"), PR, False, "build (Build): cancelled")

    def test_skipped_because_a_needed_job_failed(self):
        # This is what made the old job useless: `test` is skipped, not failed.
        self.assert_verdict(needs(build="failure", test="skipped"), PR, False,
                            "FAIL  build (Build): failure",
                            "FAIL  test (Unit Tests): skipped although it runs for this event")

    def test_pull_request_job_on_a_push(self):
        self.assert_verdict(needs(title="skipped", report="skipped"), PUSH, True,
                            "title: skipped, it does not run for the event 'push'",
                            "report: skipped, it does not run for the event 'push'")

    def test_pull_request_job_skipped_on_a_pull_request(self):
        self.assert_verdict(needs(title="skipped"), PR, False, "FAIL  title (Title Check)")
        self.assert_verdict(needs(report="skipped"), PR, False, "FAIL  report (Report)")

    def test_job_that_the_workflow_leaves_out_of_pull_requests(self):
        # A mandatory job with `if: ... == 'schedule'` is skipped on every
        # pull request. Accepting that would let it check nothing for ever.
        for condition in ("github.event_name == 'schedule'", "github.event_name == 'push'"):
            workflow = WORKFLOW.replace(
                "  build:\n    name: Build\n",
                f"  build:\n    name: Build\n    if: {condition}\n")
            self.assert_verdict(
                needs(build="skipped", test="skipped"), PR, False,
                "FAIL  build (Build): skipped, because its `if:`",
                "FAIL  test (Unit Tests): skipped, because its `if:`",
                "A mandatory job must run for every pull request",
                "2 of 5 mandatory jobs did not pass: build, test", workflow=workflow)
        # On a push the same skip is what the file asks for.
        workflow = WORKFLOW.replace("  build:\n    name: Build\n",
                                    "  build:\n    name: Build\n"
                                    "    if: github.event_name == 'schedule'\n")
        self.assert_verdict(needs(build="skipped", test="skipped", title="skipped",
                                  report="skipped"), PUSH, True, workflow=workflow)

    def test_branch_condition(self):
        self.assert_verdict(needs(title="skipped", report="skipped", sonar="skipped"),
                            PUSH, False, "FAIL  sonar (Analysis)")
        self.assert_verdict(needs(title="skipped", report="skipped", sonar="skipped"),
                            ("push", "refs/heads/feature"), True)

    def test_job_without_condition_may_never_be_skipped(self):
        for event in (PR, PUSH):
            self.assert_verdict(needs(build="skipped"), event, False, "FAIL  build (Build)")

    def test_failure_of_an_event_only_job_still_fails(self):
        self.assert_verdict(needs(title="failure", report="skipped"), PUSH, False, "title")

    def test_unknown_results_fail(self):
        for result in ("neutral", "", "SUCCESS", "timed_out"):
            self.assert_verdict(needs(test=result), PR, False, "FAIL  test")

    def test_missing_result_fails(self):
        results = json.loads(needs())
        del results["sonar"]
        self.assert_verdict(json.dumps(results), PR, False, "sonar (Analysis): no result")
        results["sonar"] = {}
        self.assert_verdict(json.dumps(results), PR, False, "sonar (Analysis): no result")

    def test_result_for_an_unlisted_job_fails(self):
        results = json.loads(needs())
        results["macos"] = {"result": "success"}
        self.assert_verdict(json.dumps(results), PR, False, "does not list: macos")

    def test_bad_input_fails(self):
        for text in ("", "{", "[]", "null", '"success"'):
            self.assert_verdict(text, PR, False, "FAIL")
        self.assert_verdict(needs(), ("", ""), False, "EVENT_NAME is empty")

    def test_condition_the_judge_cannot_read_fails(self):
        workflow = WORKFLOW.replace("if: github.event_name == 'pull_request'\n",
                                    "if: github.actor != 'dependabot[bot]'\n")
        self.assert_verdict(needs(title="skipped"), PR, False, "cannot evaluate", workflow=workflow)
        # A job that succeeded needs no evaluation.
        self.assert_verdict(needs(), PR, True, workflow=workflow)

    def test_gate_without_needs_fails(self):
        cut = WORKFLOW[:WORKFLOW.index("    needs:\n      - build")] + "    runs-on: ubuntu-latest\n"
        self.assert_verdict("{}", PR, False, "needs no job", workflow=cut)

    def test_workflow_without_the_gate_fails(self):
        self.assert_verdict(needs(), PR, False, "no job change-gates",
                            workflow=WORKFLOW.replace("  change-gates:", "  other:"))

    def test_macos_job_is_not_counted(self):
        # A cancelled macOS job is not in `needs`, so it cannot make the gate red.
        jobs = ci_workflow.read_jobs(WORKFLOW)
        self.assertNotIn("macos", jobs["change-gates"].needs)
        self.assert_verdict(needs(), PR, True)


class CommandLineTests(unittest.TestCase):
    def run_script(self, needs_json, event, ref):
        with tempfile.TemporaryDirectory(prefix="change-gates-test-") as temporary:
            path = pathlib.Path(temporary) / "ci.yml"
            path.write_text(WORKFLOW, encoding="utf-8")
            env = dict(os.environ, NEEDS=needs_json, EVENT_NAME=event, REF=ref)
            return subprocess.run(
                [sys.executable, str(SCRIPT), "--workflow", str(path)],
                capture_output=True, text=True, check=False, env=env,
            )

    def test_exit_status(self):
        self.assertEqual(self.run_script(needs(), *PR).returncode, 0)
        result = self.run_script(needs(test="failure"), *PR)
        self.assertEqual(result.returncode, 1)
        self.assertIn("FAIL  test", result.stdout)

    def test_missing_workflow_file_fails(self):
        env = dict(os.environ, NEEDS=needs(), EVENT_NAME="push", REF="refs/heads/main")
        result = subprocess.run(
            [sys.executable, str(SCRIPT), "--workflow", "/nonexistent/ci.yml"],
            capture_output=True, text=True, check=False, env=env,
        )
        self.assertEqual(result.returncode, 1)


class RealWorkflowTests(unittest.TestCase):
    """The judge and the workflow file of this repository fit together."""

    def setUp(self):
        self.text = REAL.read_text(encoding="utf-8")
        self.jobs = ci_workflow.read_jobs(self.text)
        self.wanted = self.jobs["change-gates"].needs

    def results(self, event, ref):
        results = {}
        for job in self.wanted:
            runs = ci_workflow.expected_to_run(self.jobs, job, event, ref)
            results[job] = {"result": "success" if runs else "skipped"}
        return json.dumps(results)

    def test_green_run_passes_for_both_events(self):
        for event in (PR, PUSH, ("push", "refs/heads/main")):
            passed, lines = gates.judge(self.text, self.results(*event), *event)
            self.assertTrue(passed, "\n".join(lines))

    def test_every_single_failure_turns_the_gate_red(self):
        for job in self.wanted:
            for result in ("failure", "cancelled", "skipped"):
                results = json.loads(self.results(*PR))
                results[job] = {"result": result}
                passed, lines = gates.judge(self.text, json.dumps(results), *PR)
                self.assertFalse(passed, f"{job}={result} left the gate green")
                self.assertIn(f"FAIL  {job} ", "\n".join(lines))

    def test_pull_request_only_jobs_are_not_counted_on_a_push(self):
        skipped = [job for job in self.wanted
                   if not ci_workflow.expected_to_run(self.jobs, job, *PUSH)]
        self.assertIn("semver-check", skipped)
        self.assertIn("semver-api-check", skipped)

    def test_gate_runs_when_other_jobs_fail(self):
        condition = self.jobs["change-gates"].condition or ""
        self.assertTrue(condition.startswith("always()"), condition)
        self.assertFalse(self.jobs["change-gates"].continue_on_error)

    def test_macos_tests_are_outside_the_gate(self):
        self.assertIn("test-macos", self.jobs)
        self.assertIn("runs-on: macos-latest", self.text)
        self.assertNotIn("test-macos", self.wanted)
        # The matrix of the other groups must not bring the macOS group back.
        self.assertIn("--except-runner macos", self.text)
        self.assertIn("--run-runner macos", self.text)

    def test_required_checks_of_2026_12_31_are_all_in_the_gate(self):
        # The required status checks on `develop` and `main` when this job
        # was rewritten. `main` has one more: the title check.
        required = {
            "Format Check", "Clippy Lint", "Unit Tests", "Unit Tests (formal-gate)",
            "Unit Tests (verified-boot)", "Build x86-64 Kernel", "Build AArch64 Kernel",
            "Build RISC-V Kernel", "Build Jetson Nano (Tegra X1)", "Docker Build (Local)",
            "Code Coverage", "SonarCloud Analysis", "Image Size Check (<15 MB)",
            "RISC-V QEMU Smoke Test", "TLA+ Formal Verification", "Semver PR Title Check",
        }
        names = {self.jobs[job].name for job in self.wanted}
        self.assertEqual(required - names, set())


if __name__ == "__main__":
    unittest.main()
