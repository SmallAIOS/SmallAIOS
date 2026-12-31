#!/usr/bin/env python3
"""Tests for the gate rule check: one good workflow, and bad ones for each rule."""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import pathlib
import subprocess
import sys
import tempfile
import textwrap
import unittest

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import ci_workflow  # noqa: E402

CHECK = pathlib.Path(__file__).resolve().parent / "check_ci_gates.py"
REPOSITORY = pathlib.Path(__file__).resolve().parents[1]

GOOD = """name: demo
on:
  pull_request:
jobs:
  build:
    name: Build
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      - name: Build
        run: make
  boot:
    name: Boot Test
    needs: build
    runs-on: ubuntu-latest
    steps:
      - name: Boot
        run: |
          # gate-ok: the emulator is ended by the time limit; the log is judged below
          timeout 30 emulator \\
            -serial stdio | tee boot.log || true
          grep -q banner boot.log
  title:
    name: Title Check
    if: github.event_name == 'pull_request'
    runs-on: ubuntu-latest
    steps:
      - name: Check the title
        env:
          PR_TITLE: ${{ github.event.pull_request.title }}
        run: ./check-title.sh "$PR_TITLE"
      - name: Add a label
        # gate-ok: the label is a convenience
        continue-on-error: true
        run: ./label.sh
  report:
    name: Unsafe Report (advisory)
    runs-on: ubuntu-latest
    continue-on-error: true
    steps:
      - run: cargo geiger || true
  weekly:
    name: Weekly Check
    if: github.event_name == 'schedule'
    runs-on: ubuntu-latest
    steps:
      - run: make weekly

  # not-gated: weekly -- runs weekly only
  change-gates:
    name: Change Gates
    if: always() && github.event_name == 'pull_request'
    needs: [build, boot, title]
    runs-on: ubuntu-latest
    steps:
      - run: python3 scripts/judge_change_gates.py
"""
OTHER = """name: release
on:
  push:
    tags: ["v*"]
jobs:
    publish:
        runs-on: ubuntu-latest
        steps:
            - name: Notes
              run: |
                  echo "$GITHUB_REF_NAME"
"""


class RuleTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="ci-gates-test-")
        self.addCleanup(temporary.cleanup)
        self.root = pathlib.Path(temporary.name)
        self.workflows = self.root / ".github/workflows"
        self.workflows.mkdir(parents=True)
        (self.workflows / "ci.yml").write_text(GOOD, encoding="utf-8")
        (self.workflows / "release.yml").write_text(OTHER, encoding="utf-8")

    def check(self):
        result = subprocess.run(
            [sys.executable, str(CHECK), "--root", str(self.root)],
            capture_output=True, text=True, check=False,
        )
        return result.returncode, result.stdout + result.stderr

    def assert_bad(self, old, new, *texts, name="ci.yml", text=GOOD, code=1):
        self.assertIn(old, text)
        (self.workflows / name).write_text(text.replace(old, new, 1), encoding="utf-8")
        got, output = self.check()
        self.assertEqual(got, code, output)
        for part in texts:
            self.assertIn(part, output)
        return output

    def test_good_workflow_passes(self):
        code, output = self.check()
        self.assertEqual(code, 0, output)
        self.assertIn("keeps its gate rules", output)

    # Rule 1
    def test_mandatory_job_that_ignores_its_errors(self):
        self.assert_bad("    name: Build\n", "    name: Build\n    continue-on-error: true\n",
                        "ci.yml:5: job build (Build) sets `continue-on-error: true`")

    def test_not_gated_job_that_ignores_its_errors(self):
        self.assert_bad("    name: Weekly Check\n",
                        "    name: Weekly Check\n    continue-on-error: true\n",
                        "job weekly (Weekly Check) sets `continue-on-error: true`")

    def test_step_of_a_mandatory_job_that_ignores_its_errors(self):
        self.assert_bad("        # gate-ok: the label is a convenience\n", "",
                        "step \"Add a label\" sets `continue-on-error: true` without")
        self.assert_bad("        # gate-ok: the label is a convenience\n", "        # gate-ok:\n",
                        "without a `# gate-ok:` reason")

    # Rule 2
    def test_result_thrown_away_in_a_mandatory_job(self):
        output = self.assert_bad(
            "          # gate-ok: the emulator is ended by the time limit; the log is judged below\n",
            "", "mandatory job boot: `|| true` throws the result")
        self.assertIn("ci.yml:20:", output)
        self.assert_bad("        run: make\n", "        run: make || true\n",
                        "ci.yml:11: mandatory job build: `|| true`")

    def test_reason_on_the_line_itself_counts(self):
        (self.workflows / "ci.yml").write_text(
            GOOD.replace("        run: make\n",
                         "        run: make || true  # gate-ok: trial\n"), encoding="utf-8")
        self.assertEqual(self.check()[0], 0)

    def test_or_true_in_a_comment_or_an_advisory_job_is_fine(self):
        (self.workflows / "ci.yml").write_text(
            GOOD.replace("        run: make\n",
                         "        run: |\n          # never write || true here\n          make\n"),
            encoding="utf-8")
        self.assertEqual(self.check()[0], 0)

    # Rule 3
    def test_job_in_no_class(self):
        self.assert_bad("  # not-gated: weekly -- runs weekly only\n", "",
                        "job weekly (Weekly Check) is neither needed by change-gates")
        self.assert_bad("needs: [build, boot, title]", "needs: [build, boot]",
                        "job title (Title Check) is neither needed by change-gates")
        self.assert_bad("    name: Unsafe Report (advisory)\n    runs-on: ubuntu-latest\n"
                        "    continue-on-error: true\n",
                        "    name: Unsafe Report\n    runs-on: ubuntu-latest\n",
                        "job report (Unsafe Report) is neither needed")

    def test_job_in_two_classes(self):
        self.assert_bad("needs: [build, boot, title]", "needs: [build, boot, title, report]",
                        "is mandatory and advisory at once")
        self.assert_bad("needs: [build, boot, title]", "needs: [build, boot, title, weekly]",
                        "is mandatory and not-gated at once")
        self.assert_bad("# not-gated: weekly -- runs weekly only",
                        "# not-gated: weekly -- runs weekly only\n  # not-gated: report -- x",
                        "is advisory and not-gated at once")

    def test_bad_not_gated_lines(self):
        self.assert_bad("# not-gated: weekly -- runs weekly only", "# not-gated: weekly",
                        "write `# not-gated: <job> -- <reason>`")
        self.assert_bad("# not-gated: weekly -- runs weekly only",
                        "# not-gated: weekly -- a\n  # not-gated: ghost -- b",
                        "not-gated names ghost, which does not exist")
        self.assert_bad("# not-gated: weekly -- runs weekly only",
                        "# not-gated: weekly -- a\n  # not-gated: weekly -- b",
                        "weekly has two not-gated lines")

    # Rule 4
    def test_text_from_outside_in_a_script(self):
        self.assert_bad('run: ./check-title.sh "$PR_TITLE"',
                        'run: ./check-title.sh "${{ github.event.pull_request.title }}"',
                        "ci.yml:31: text from outside (`github.event.pull_request.title`)")
        self.assert_bad("        run: make\n",
                        "        run: |\n          echo start\n"
                        "          git checkout ${{github.head_ref}}\n",
                        "ci.yml:13: text from outside (`github.head_ref`)")

    def test_text_from_outside_in_an_advisory_job_and_in_another_file(self):
        self.assert_bad("      - run: cargo geiger || true",
                        "      - run: echo ${{ github.event.issue.title }}",
                        "text from outside")
        self.assert_bad('echo "$GITHUB_REF_NAME"', 'echo "${{ github.event.release.name }}"',
                        "release.yml:11: text from outside", name="release.yml", text=OTHER)

    def test_event_name_and_env_are_not_text_from_outside(self):
        (self.workflows / "ci.yml").write_text(
            GOOD.replace("        run: make\n",
                         "        run: make EVENT=${{ github.event_name }} N=${{ matrix.n }}\n"),
            encoding="utf-8")
        self.assertEqual(self.check()[0], 0)

    # Rule 5
    def test_gate_without_always(self):
        self.assert_bad("if: always() && github.event_name == 'pull_request'",
                        "if: github.event_name == 'pull_request'", "must run with `if: always()")
        self.assert_bad("    if: always() && github.event_name == 'pull_request'\n", "",
                        "must run with `if: always()")

    def test_gate_that_ignores_its_errors(self):
        self.assert_bad("    name: Change Gates\n",
                        "    name: Change Gates\n    continue-on-error: true\n",
                        "change-gates must not ignore its errors")

    def test_gate_needs_unknown_or_no_job(self):
        self.assert_bad("needs: [build, boot, title]", "needs: [build, boot, title, ghost]",
                        "change-gates needs ghost, which does not exist")
        self.assert_bad("    needs: [build, boot, title]\n", "", "change-gates needs no job")

    def test_no_gate(self):
        self.assert_bad("  change-gates:\n", "  other-gate:\n", "there is no job change-gates")

    def test_mandatory_job_needs_a_job_outside_the_gate(self):
        self.assert_bad("needs: [build, boot, title]", "needs: [boot, title]",
                        "mandatory job boot needs build, which is outside the gate")

    def test_condition_the_judge_cannot_evaluate(self):
        self.assert_bad("    if: github.event_name == 'pull_request'\n",
                        "    if: github.actor != 'dependabot[bot]'\n",
                        "mandatory job title: cannot evaluate")

    def test_missing_or_unreadable_main_file(self):
        (self.workflows / "ci.yml").unlink()
        code, output = self.check()
        self.assertEqual(code, 2, output)
        (self.workflows / "ci.yml").write_text("name: x\n", encoding="utf-8")
        code, output = self.check()
        self.assertEqual(code, 2, output)
        self.assertIn("no line 'jobs:'", output)


class ReaderTests(unittest.TestCase):
    def test_needs_in_three_spellings(self):
        for needs in ("needs: [a, b]", "needs:\n      - a\n      # why\n      - b", "needs: a"):
            text = textwrap.dedent("""\
                jobs:
                  a:
                    name: A
                  b:
                    name: B
                  c:
                    name: "C: quoted"   # comment
                    NEEDS
                    if: github.event_name == 'push'
                    steps:
                      - run: echo one
            """).replace("NEEDS", needs)
            job = ci_workflow.read_jobs(text)["c"]
            self.assertEqual(job.needs, ["a", "b"] if "b" in needs else ["a"])
            self.assertEqual((job.name, job.condition), ("C: quoted", "github.event_name == 'push'"))
            self.assertEqual(job.steps[0].run, "echo one")

    def test_conditions(self):
        runs = ci_workflow.job_runs
        self.assertTrue(runs(None, "push", "x"))
        self.assertTrue(runs("github.event_name == 'push'", "push", "x"))
        self.assertFalse(runs("github.event_name == 'push'", "pull_request", "x"))
        both = "${{ github.event_name == 'schedule' || github.ref == 'refs/heads/main' }}"
        self.assertTrue(runs(both, "push", "refs/heads/main"))
        self.assertFalse(runs(both, "push", "refs/heads/develop"))
        for bad in ("always()", "github.event_name != 'push'", "success() && x", "true"):
            with self.assertRaises(ci_workflow.ConditionError):
                runs(bad, "push", "x")

    def test_reader_agrees_with_a_yaml_parser(self):
        try:
            import yaml
        except ImportError:
            self.skipTest("PyYAML is not installed")
        for path in sorted((REPOSITORY / ".github/workflows").glob("*.yml")):
            text = path.read_text(encoding="utf-8")
            document = yaml.safe_load(text)
            theirs = []
            for job in document["jobs"].values():
                theirs += [step["run"] for step in job.get("steps", []) if "run" in step]
            mine = [line for _, line in ci_workflow.script_lines(text)]
            self.assertEqual(" ".join(" ".join(mine).split()),
                             " ".join(" ".join(theirs).split()), path.name)
            if path.name != "ci.yml":
                continue
            jobs = ci_workflow.read_jobs(text)
            self.assertEqual(list(jobs), list(document["jobs"]))
            for job_id, theirs in document["jobs"].items():
                needs = theirs.get("needs", [])
                needs = [needs] if isinstance(needs, str) else needs
                mine = jobs[job_id]
                self.assertEqual(
                    (mine.name, mine.needs, mine.condition, mine.continue_on_error),
                    (theirs.get("name", ""), needs, theirs.get("if"),
                     bool(theirs.get("continue-on-error", False))), job_id)
                self.assertEqual(
                    [(s.name, s.continue_on_error, s.run is None) for s in mine.steps],
                    [(s.get("name", ""), bool(s.get("continue-on-error", False)), "run" not in s)
                     for s in theirs["steps"]], job_id)


class RepositoryTests(unittest.TestCase):
    def test_the_repository_keeps_the_rules(self):
        result = subprocess.run([sys.executable, str(CHECK)], capture_output=True, text=True,
                                check=False)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)


if __name__ == "__main__":
    unittest.main()
