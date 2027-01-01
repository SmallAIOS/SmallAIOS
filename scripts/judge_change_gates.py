#!/usr/bin/env python3
"""Judge the results of the jobs that "Change Gates" needs.

The job "Change Gates" runs with `if: always()` and hands the results of
all its `needs` to this script. The script succeeds only if every one of
them succeeded. `failure`, `cancelled` and `skipped` all fail, with one
exception: on an event other than a pull request, a job is allowed to be
skipped when its own `if:` in the workflow file (or that of a job it
needs) says that it does not run for this event, for example a
pull-request-only job on a push. On a pull request every mandatory job
must run: a job that is skipped there checks nothing, whatever its `if:`
says (scripts/check_ci_gates.py rejects such an `if:` beforehand).

Input, from the environment:
    NEEDS        JSON of the `needs` context: {"job-id": {"result": "..."}}
    EVENT_NAME   github.event_name
    REF          github.ref

Exit status: 0 every mandatory job passed, 1 otherwise (each failing job
is named).
"""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import argparse
import json
import os
import pathlib
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import ci_workflow  # noqa: E402

ROOT = pathlib.Path(__file__).resolve().parents[1]
WORKFLOW = ".github/workflows/ci.yml"
GATE = "change-gates"


def judge(workflow_text, needs_json, event, ref):
    """Return (passed, [lines to print])."""
    try:
        jobs = ci_workflow.read_jobs(workflow_text)
    except ci_workflow.WorkflowError as error:
        return False, [f"FAIL: cannot read the workflow file: {error}"]
    if GATE not in jobs:
        return False, [f"FAIL: the workflow file has no job {GATE}"]
    wanted = jobs[GATE].needs
    if not wanted:
        return False, [f"FAIL: {GATE} needs no job, so it would check nothing"]
    try:
        results = json.loads(needs_json)
    except (TypeError, ValueError) as error:
        return False, [f"FAIL: NEEDS is not JSON: {error}"]
    if not isinstance(results, dict):
        return False, ["FAIL: NEEDS is not a JSON object"]
    if not event:
        return False, ["FAIL: EVENT_NAME is empty"]

    lines, failed = [], []
    for job_id in wanted:
        name = jobs[job_id].name if job_id in jobs else "?"
        entry = results.get(job_id)
        result = entry.get("result") if isinstance(entry, dict) else None
        if result is None:
            failed.append(job_id)
            lines.append(f"FAIL  {job_id} ({name}): no result was handed over")
            continue
        if result == "success":
            lines.append(f"ok    {job_id}: success")
            continue
        try:
            expected = ci_workflow.expected_to_run(jobs, job_id, event, ref)
        except (ci_workflow.ConditionError, ci_workflow.WorkflowError) as error:
            failed.append(job_id)
            lines.append(f"FAIL  {job_id} ({name}): {result}, and {error}")
            continue
        if result == "skipped" and not expected and event != "pull_request":
            lines.append(f"ok    {job_id}: skipped, it does not run for the event '{event}'")
            continue
        failed.append(job_id)
        reason = result
        if result == "skipped" and not expected:
            reason = ("skipped, because its `if:` (or that of a job it needs) leaves it out "
                      "for a pull request. A mandatory job must run for every pull request")
        elif result == "skipped":
            reason = "skipped although it runs for this event (a job it needs did not pass)"
        lines.append(f"FAIL  {job_id} ({name}): {reason}")
    extra = sorted(set(results) - set(wanted))
    if extra:
        failed.extend(extra)
        lines.append("FAIL  results for jobs that the workflow file does not list: "
                     + ", ".join(extra))
    if failed:
        lines.append(f"FAIL: {len(failed)} of {len(wanted)} mandatory jobs did not pass: "
                     + ", ".join(failed))
        return False, lines
    lines.append(f"All {len(wanted)} mandatory jobs passed.")
    return True, lines


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--workflow", type=pathlib.Path, default=ROOT / WORKFLOW)
    args = parser.parse_args(argv)
    try:
        text = args.workflow.read_text(encoding="utf-8")
    except OSError as error:
        print(f"FAIL: cannot read {args.workflow}: {error}")
        return 1
    passed, lines = judge(text, os.environ.get("NEEDS", ""),
                          os.environ.get("EVENT_NAME", ""), os.environ.get("REF", ""))
    print("\n".join(lines))
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main())
