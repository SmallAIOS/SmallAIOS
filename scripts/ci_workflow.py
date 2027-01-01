#!/usr/bin/env python3
"""Read the parts of a GitHub workflow file that the gate checks need.

This is not a YAML parser. It reads the plain layout that
.github/workflows/ci.yml uses (jobs at two spaces, job keys at four, steps
at six, step keys at eight) and nothing else, so that the checks need no
package that the CI machine may lack. scripts/test_check_ci_gates.py
compares it with a real YAML parser where one is installed.
"""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import re
from dataclasses import dataclass, field


class WorkflowError(Exception):
    """The workflow file does not have the layout this reader knows."""


class ConditionError(Exception):
    """An `if:` is not in the simple form the gate can evaluate."""


@dataclass
class Step:
    line: int                      # 1-based line of the step's dash
    name: str = ""
    run: str | None = None         # text of the script
    run_line: int = 0              # 1-based line of the first script line
    continue_on_error: bool = False
    continue_on_error_line: int = 0
    condition: str | None = None   # the step's own `if:`
    condition_line: int = 0
    shell: str | None = None       # the step's own `shell:`
    shell_line: int = 0


@dataclass
class Job:
    job_id: str
    line: int
    name: str = ""
    needs: list = field(default_factory=list)
    condition: str | None = None
    condition_line: int = 0
    continue_on_error: bool = False
    defaults_line: int = 0         # line of a `defaults:` of the job, 0 if none
    steps: list = field(default_factory=list)


JOB = re.compile(r"^  ([A-Za-z0-9_-]+):\s*(#.*)?$")
JOB_KEY = re.compile(r"^    ([A-Za-z0-9_-]+):\s*(.*?)\s*$")
STEP = re.compile(r"^      - (.*)$")
STEP_KEY = re.compile(r"^        ([A-Za-z0-9_-]+):\s*(.*?)\s*$")
LIST_ITEM = re.compile(r"^      - ([A-Za-z0-9_-]+)\s*(#.*)?$")
BLOCK = re.compile(r"^[|>][+-]?\s*(#.*)?$")


def _scalar(value):
    value = re.sub(r"\s+#.*$", "", value).strip()
    if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
        value = value[1:-1]
    return value


def _ignores_errors(value):
    """Is this value of `continue-on-error` anything but a plain `false`?

    GitHub accepts `true`, `True`, `${{ true }}` and any expression. Only a
    written `false` is certain not to ignore errors, so everything else
    counts as set.
    """
    return _scalar(value).lower() != "false"


def _indent(line):
    return len(line) - len(line.lstrip(" "))


def read_jobs(text):
    """Return {job id: Job} in file order."""
    lines = text.splitlines()
    try:
        start = lines.index("jobs:")
    except ValueError:
        raise WorkflowError("no line 'jobs:'") from None
    jobs = {}
    job = None
    step = None
    in_steps = False
    index = start + 1
    while index < len(lines):
        line = lines[index]
        number = index + 1
        index += 1
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        if _indent(line) == 0:
            break                      # a new top-level key ends the jobs
        match = JOB.match(line)
        if match:
            job = Job(job_id=match.group(1), line=number)
            if job.job_id in jobs:
                raise WorkflowError(f"line {number}: job {job.job_id} is there twice")
            jobs[job.job_id] = job
            step, in_steps = None, False
            continue
        if job is None:
            raise WorkflowError(f"line {number}: text before the first job")
        match = JOB_KEY.match(line)
        if match:
            key, value = match.groups()
            step, in_steps = None, key == "steps"
            if key == "name":
                job.name = _scalar(value)
            elif key == "if":
                if BLOCK.match(value):
                    raise WorkflowError(f"line {number}: write the `if` of a job on one line")
                job.condition = _scalar(value)
                job.condition_line = number
            elif key == "continue-on-error":
                job.continue_on_error = _ignores_errors(value)
            elif key == "defaults":
                job.defaults_line = number
            elif key == "needs":
                value = re.sub(r"\s+#.*$", "", value)
                if value.startswith("["):
                    if not value.endswith("]"):
                        raise WorkflowError(f"line {number}: write `needs` on one line or as a list")
                    job.needs = [n.strip() for n in value[1:-1].split(",") if n.strip()]
                elif value:
                    job.needs = [_scalar(value)]
                else:
                    while index < len(lines):
                        item = LIST_ITEM.match(lines[index])
                        if item:
                            job.needs.append(item.group(1))
                        elif lines[index].strip() and not lines[index].lstrip().startswith("#"):
                            break
                        index += 1
            continue
        if not in_steps:
            continue
        match = STEP.match(line)
        key_match = STEP_KEY.match(line)
        if match:
            step = Step(line=number)
            job.steps.append(step)
            key_match = re.match(r"^([A-Za-z0-9_-]+):\s*(.*?)\s*$", match.group(1))
        if key_match and step is not None:
            key, value = key_match.groups()
            if key == "name":
                step.name = _scalar(value)
            elif key == "continue-on-error":
                step.continue_on_error = _ignores_errors(value)
                step.continue_on_error_line = number
            elif key == "if":
                step.condition, step.condition_line = _scalar(value), number
            elif key == "shell":
                step.shell, step.shell_line = _scalar(value), number
            elif key == "run":
                if BLOCK.match(value):
                    body = []
                    step.run_line = index + 1
                    while index < len(lines) and (
                            not lines[index].strip() or _indent(lines[index]) > 8):
                        body.append(lines[index])
                        index += 1
                    while body and not body[-1].strip():
                        body.pop()
                    step.run = "\n".join(body)
                else:
                    step.run, step.run_line = value, number
    if not jobs:
        raise WorkflowError("no jobs found")
    return jobs


def script_lines(text, keys=("run",)):
    """Yield (line number, text) for every line of every `run:` script.

    `keys` names the keys whose text counts as a script; add "script" for
    the JavaScript of actions/github-script. Unlike read_jobs() this follows
    indentation only, so it works for any workflow file, whatever its layout.
    """
    pattern = re.compile(r"^(\s*)(- )?(?:%s):\s*(.*?)\s*$" % "|".join(map(re.escape, keys)))
    lines = text.splitlines()
    index = 0
    while index < len(lines):
        match = pattern.match(lines[index])
        index += 1
        if not match or lines[index - 1].lstrip().startswith("#"):
            continue
        key_indent = len(match.group(1)) + (2 if match.group(2) else 0)
        if not BLOCK.match(match.group(3)):
            if match.group(3):
                yield index, match.group(3)
            continue
        while index < len(lines) and (
                not lines[index].strip() or _indent(lines[index]) > key_indent):
            yield index + 1, lines[index]
            index += 1


TERM = re.compile(r"^github\.(event_name|ref)\s*==\s*'([^']*)'$")


def _expression(condition):
    text = condition.strip()
    if text.startswith("${{") and text.endswith("}}"):
        text = text[3:-2].strip()
    return text


def gate_runs(condition, event, ref):
    """Say whether the gate job with this `if:` runs for the event and ref.

    The gate must run although a job it needs failed, so its `if:` is
    `always()`, alone or followed by `&&` and a condition of the form that
    job_runs() knows. Anything else raises ConditionError: without
    `always()` GitHub skips the gate when a job it needs did not pass.
    """
    text = _expression(condition or "")
    if text == "always()":
        return True
    match = re.match(r"^always\(\)\s*&&\s*(\S.*)$", text)
    if not match:
        raise ConditionError(
            f"`if: {condition}` does not begin with `always()` alone or `always() && ...`")
    return job_runs(match.group(1), event, ref)


def job_runs(condition, event, ref):
    """Say whether a job with this `if:` runs for the event and ref.

    Known form: terms `github.event_name == '...'` or `github.ref == '...'`,
    joined by `||`, with or without one pair of brackets around the whole.
    No `if:` means the job always runs.
    """
    if condition is None or condition == "":
        return True
    text = _expression(condition)
    if text.startswith("(") and text.endswith(")") and "(" not in text[1:] and ")" not in text[:-1]:
        text = text[1:-1].strip()
    result = False
    for term in text.split("||"):
        match = TERM.match(term.strip())
        if not match:
            raise ConditionError(
                f"cannot evaluate `if: {condition}`: only `github.event_name == '...'` and "
                "`github.ref == '...'` joined by `||` are known")
        actual = event if match.group(1) == "event_name" else ref
        result = result or actual == match.group(2)
    return result


def expected_to_run(jobs, job_id, event, ref, _seen=()):
    """A job runs when its own `if:` holds and every job it needs runs."""
    if job_id in _seen:
        raise WorkflowError(f"jobs need each other in a circle: {job_id}")
    job = jobs.get(job_id)
    if job is None:
        raise WorkflowError(f"a job needs {job_id}, which does not exist")
    if not job_runs(job.condition, event, ref):
        return False
    return all(expected_to_run(jobs, need, event, ref, _seen + (job_id,)) for need in job.needs)
