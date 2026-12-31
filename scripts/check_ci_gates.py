#!/usr/bin/env python3
"""Check that the CI workflow keeps its own rules about gates.

A job is *mandatory* when "Change Gates" needs it. The check fails when:

  1. a job sets `continue-on-error: true` and does not have "advisory" in
     its name; or a step of a mandatory job sets it without a reason;
  2. a script of a mandatory job has `|| true` without a reason: it throws
     the result of a tool away;
  3. a job is neither mandatory, nor named "advisory", nor named in a
     `# not-gated: <job> -- <reason>` line; or it is in two of these
     classes at once;
  4. a script of any job in any workflow file contains text from outside
     (`${{ github.event.* }}` or `${{ github.head_ref }}`, for example the
     title or the branch name of a pull request). Such text must be handed
     over through `env:`, or it can run as a command;
  5. the gate itself is weak: it does not run with `always()`, ignores its
     errors, needs a job that does not exist, or a mandatory job needs a
     job outside the gate or has an `if:` that the judge cannot evaluate.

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
THROWN_AWAY = re.compile(r"\|\|\s*true\b")
EXPRESSION = re.compile(r"\$\{\{(.*?)\}\}", re.S)
OUTSIDE = re.compile(r"\bgithub\.(event\.[A-Za-z_]|head_ref\b)")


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
    for number, line in ci_workflow.script_lines(text):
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
    if not (gate.condition or "").startswith("always()"):
        problem(gate.line, f"{GATE} must run with `if: always() ...`, or it is skipped "
                           "when a job it needs fails, and a skipped check counts as passed")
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
            problem(job.line, f"job {job.job_id} ({job.name}) sets `continue-on-error: true` "
                              "but is not named \"advisory\"")
        if job.job_id not in mandatory:
            continue
        for step in job.steps:
            if step.continue_on_error and not has_reason(
                    lines, step.continue_on_error_line, step.continue_on_error_line):
                problem(step.continue_on_error_line,
                        f"mandatory job {job.job_id}: step \"{step.name}\" sets "
                        "`continue-on-error: true` without a `# gate-ok:` reason")
            # Rule 2: results that are thrown away.
            if step.run is None:
                continue
            for offset, line in enumerate(step.run.split("\n")):
                number = step.run_line + offset
                if THROWN_AWAY.search(line.split("#", 1)[0]) and not has_reason(
                        lines, command_start(lines, number), number):
                    problem(number, f"mandatory job {job.job_id}: `|| true` throws the result of "
                                    "a command away, without a `# gate-ok:` reason")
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
