#!/usr/bin/env python3
"""Check that the CI workflow keeps its own rules about gates.

A job is *mandatory* when "Change Gates" needs it. The check fails when:

  1. a job sets `continue-on-error` to anything but `false` and does not
     have "advisory" in its name; or a step of a mandatory job sets it
     without a reason;
  2. a mandatory job can leave a failure unseen without a reason: a script
     ends a command with `|| true`, `|| :`, `|| echo ...` or `|| exit 0`,
     or switches the stop on errors off (`set +e`, `set +o pipefail`); a
     step has an `if:` that can leave it out (all but `always()`,
     `!cancelled()` and `success() || failure()`, and `failure()` on a step
     that runs no script); a step chooses a `shell:` other than `bash`; or
     the job has `defaults:` of its own;
  3. a job is neither mandatory, nor named "advisory", nor named in a
     `# not-gated: <job> -- <reason>` line; or it is in two of these
     classes at once;
  4. a script of any job in any workflow file contains text from outside
     (`${{ github.event.* }}`, `${{ github.head_ref }}` or
     `${{ github.ref_name }}`, for example the title or the branch name of
     a pull request). Scripts are `run:` and the `script:` of
     actions/github-script. Such text must be handed over through `env:`,
     or it can run as a command;
  5. the gate itself is weak: its `if:` is not `always()`, alone or with a
     condition that holds for pull requests and pushes; it ignores its
     errors; it needs a job that does not exist; or a mandatory job needs a
     job outside the gate, has an `if:` that the judge cannot evaluate, or
     does not run for a pull request (the judge accepts a skipped job that
     the event does not have, so such a job would never be checked).

A reason is a comment `# gate-ok: <why>` on the line itself or directly
above the command or the key.

Usage:
    check_ci_gates.py [--root DIR]

Exit status: 0 the rules are kept, 1 they are not (each problem is printed
with file and line), 2 a workflow file cannot be read.
"""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import argparse
import pathlib
import re
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import ci_workflow  # noqa: E402

ROOT = pathlib.Path(__file__).resolve().parents[1]
WORKFLOWS = ".github/workflows"
MAIN = "ci.yml"
GATE = "change-gates"
EVENTS = (("pull_request", "refs/pull/1/merge"), ("push", "refs/heads/develop"))

REASON = re.compile(r"#\s*gate-ok:\s*\S")
NOT_GATED = re.compile(r"^\s*#\s*not-gated:\s*(.*)$")
NOT_GATED_ENTRY = re.compile(r"^([A-Za-z0-9_-]+)\s+--\s+(\S.*)$")
THROWN_AWAY = re.compile(r"\|\|\s*(true\b|:(?=\s|;|$)|echo\b|exit\s+0\b)")
NO_STOP = re.compile(r"\bset\s+(\+[a-zA-Z]*e[a-zA-Z]*\b|\+o\s+(errexit|pipefail)\b)")
EXPRESSION = re.compile(r"\$\{\{(.*?)\}\}", re.S)
OUTSIDE = re.compile(r"\bgithub\.(event\.[A-Za-z_]|head_ref\b|ref_name\b)")
SCRIPT_KEYS = ("run", "script")
# A step with one of these runs whenever the job got as far as the step.
STEP_ALWAYS = ("always()", "!cancelled()", "success() || failure()")
PULL_REQUEST = EVENTS[0]


def is_advisory(job):
    return "advisory" in job.name.lower()


def has_reason(lines, first, last):
    """Is there a `# gate-ok:` on lines first..last (1-based) or directly above?"""
    if any(REASON.search(lines[n - 1]) for n in range(first, last + 1)):
        return True
    above = first - 1
    while above >= 1 and lines[above - 1].lstrip().startswith("#"):
        if REASON.search(lines[above - 1]):
            return True
        above -= 1
    return False


def command_start(lines, number):
    """Line where the shell command that ends on `number` begins."""
    while number > 1 and lines[number - 2].rstrip().endswith("\\"):
        number -= 1
    return number


def check_outside_text(path, text):
    """Rule 4, for one workflow file of any layout."""
    problems = []
    for number, line in ci_workflow.script_lines(text, SCRIPT_KEYS):
        for expression in EXPRESSION.findall(line):
            if OUTSIDE.search(expression):
                problems.append(
                    f"{path}:{number}: text from outside (`{expression.strip()}`) inside a "
                    "script. Hand it over through `env:`")
    return problems


def check_gates(path, text):
    """Rules 1, 2, 3 and 5, for the main workflow file."""
    lines = text.splitlines()
    jobs = ci_workflow.read_jobs(text)
    problems = []

    def problem(line, message):
        problems.append(f"{path}:{line}: {message}")

    gate = jobs.get(GATE)
    if gate is None:
        return [f"{path}: there is no job {GATE}"]
    mandatory = list(gate.needs)

    # Rule 5: the gate itself.
    for event, ref in EVENTS:
        try:
            runs = ci_workflow.gate_runs(gate.condition, event, ref)
        except ci_workflow.ConditionError as error:
            problem(gate.line, f"{GATE} must run with `if: always() ...`, or it is skipped "
                               "when a job it needs fails, and a skipped check counts as "
                               f"passed: {error}")
            break
        if not runs:
            problem(gate.condition_line,
                    f"{GATE} does not run for the event '{event}': GitHub would skip it, "
                    "and a skipped check counts as passed")
    if gate.continue_on_error or is_advisory(gate):
        problem(gate.line, f"{GATE} must not ignore its errors or be named advisory")
    if not mandatory:
        problem(gate.line, f"{GATE} needs no job")
    if len(set(mandatory)) != len(mandatory):
        problem(gate.line, f"{GATE} needs a job twice")
    for job_id in mandatory:
        if job_id not in jobs:
            problem(gate.line, f"{GATE} needs {job_id}, which does not exist")
    mandatory = [job_id for job_id in mandatory if job_id in jobs]

    # Rule 3: every job has exactly one class.
    not_gated = {}
    for number, line in enumerate(lines, 1):
        match = NOT_GATED.match(line)
        if not match:
            continue
        entry = NOT_GATED_ENTRY.match(match.group(1).strip())
        if not entry:
            problem(number, "write `# not-gated: <job> -- <reason>`")
        elif entry.group(1) in not_gated:
            problem(number, f"{entry.group(1)} has two not-gated lines")
        else:
            not_gated[entry.group(1)] = number
    for job_id, number in not_gated.items():
        if job_id not in jobs:
            problem(number, f"not-gated names {job_id}, which does not exist")
    for job in jobs.values():
        if job.job_id == GATE:
            continue
        classes = [name for name, member in (
            ("mandatory", job.job_id in mandatory),
            ("advisory", is_advisory(job)),
            ("not-gated", job.job_id in not_gated),
        ) if member]
        if not classes:
            problem(job.line, f"job {job.job_id} ({job.name}) is neither needed by {GATE}, nor "
                              "named \"advisory\", nor named in a `# not-gated:` line")
        elif len(classes) > 1:
            problem(job.line, f"job {job.job_id} ({job.name}) is {' and '.join(classes)} "
                              "at once; choose one")

    for job in jobs.values():
        # Rule 1: errors of a whole job are ignored only in advisory jobs.
        if job.continue_on_error and not is_advisory(job):
            problem(job.line, f"job {job.job_id} ({job.name}) sets `continue-on-error` "
                              "but is not named \"advisory\"")
        if job.job_id not in mandatory:
            continue
        for step in job.steps:
            if step.continue_on_error and not has_reason(
                    lines, step.continue_on_error_line, step.continue_on_error_line):
                problem(step.continue_on_error_line,
                        f"mandatory job {job.job_id}: step \"{step.name}\" sets "
                        "`continue-on-error` without a `# gate-ok:` reason")
            # Rule 2: ways to leave a failure unseen.
            if step.condition is not None and not has_reason(
                    lines, step.condition_line, step.condition_line):
                harmless = " ".join(step.condition.split()) in STEP_ALWAYS or (
                    step.condition.strip() == "failure()" and step.run is None)
                if not harmless:
                    problem(step.condition_line,
                            f"mandatory job {job.job_id}: step \"{step.name}\" has "
                            f"`if: {step.condition}` and can be left out, without a "
                            "`# gate-ok:` reason")
            if step.shell is not None and step.shell != "bash" and not has_reason(
                    lines, step.shell_line, step.shell_line):
                problem(step.shell_line,
                        f"mandatory job {job.job_id}: step \"{step.name}\" chooses "
                        f"`shell: {step.shell}`; only plain `bash` stops at an error and in a "
                        "pipe. No `# gate-ok:` reason")
            if step.run is None:
                continue
            for offset, line in enumerate(step.run.split("\n")):
                number = step.run_line + offset
                code = line.split("#", 1)[0]
                if THROWN_AWAY.search(code) and not has_reason(
                        lines, command_start(lines, number), number):
                    problem(number, f"mandatory job {job.job_id}: `|| true`, `|| :`, `|| echo` "
                                    "or `|| exit 0` throws the result of a command away, "
                                    "without a `# gate-ok:` reason")
                if NO_STOP.search(code) and not has_reason(lines, number, number):
                    problem(number, f"mandatory job {job.job_id}: the script switches the stop "
                                    "on errors off, without a `# gate-ok:` reason")
        if job.defaults_line and not has_reason(lines, job.defaults_line, job.defaults_line):
            problem(job.defaults_line,
                    f"mandatory job {job.job_id} has `defaults:` of its own; they replace the "
                    "`shell: bash` of the file. No `# gate-ok:` reason")
        # Rule 5: what the judge relies on.
        for need in job.needs:
            if need in jobs and need not in mandatory:
                problem(job.line, f"mandatory job {job.job_id} needs {need}, which is outside "
                                  f"the gate: add {need} to the needs of {GATE}")
        for event, ref in EVENTS:
            try:
                ci_workflow.job_runs(job.condition, event, ref)
            except ci_workflow.ConditionError as error:
                problem(job.line, f"mandatory job {job.job_id}: {error}")
                break
        else:
            try:
                runs = ci_workflow.expected_to_run(jobs, job.job_id, *PULL_REQUEST)
            except (ci_workflow.ConditionError, ci_workflow.WorkflowError):
                runs = True            # reported at the job that causes it
            if not runs:
                problem(job.condition_line or job.line,
                        f"mandatory job {job.job_id} does not run for a pull request, so "
                        "no change would ever be checked by it. Let it run for pull "
                        f"requests, or take it out of the needs of {GATE} and name it in a "
                        "`# not-gated:` line")
    return problems


def run(root):
    """Return (problems, files that could not be read)."""
    problems, unreadable = [], []
    directory = root / WORKFLOWS
    files = sorted(directory.glob("*.yml")) + sorted(directory.glob("*.yaml"))
    if not (directory / MAIN).is_file():
        unreadable.append(f"{WORKFLOWS}/{MAIN}: no such file")
    for path in files:
        shown = f"{WORKFLOWS}/{path.name}"
        try:
            text = path.read_text(encoding="utf-8")
            problems += check_outside_text(shown, text)
            if path.name == MAIN:
                problems += check_gates(shown, text)
        except (OSError, ci_workflow.WorkflowError) as error:
            unreadable.append(f"{shown}: {error}")
    return problems, unreadable


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--root", type=pathlib.Path, default=ROOT)
    args = parser.parse_args(argv)
    problems, unreadable = run(args.root)
    for line in unreadable:
        print(f"ERROR: {line}")
    for line in problems:
        print(line)
    if unreadable:
        return 2
    if problems:
        print(f"FAIL: {len(problems)} problem(s) with the gate rules.")
        return 1
    print("The CI workflow keeps its gate rules.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
