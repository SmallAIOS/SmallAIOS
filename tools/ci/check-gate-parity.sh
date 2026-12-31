#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# Gate parity check: compare what the workflow means to be mandatory with
# what GitHub enforces.
#
# SmallAIOS gates merges through two lists that are maintained separately and
# can drift apart without a sign:
#
#   1. The `change-gates` job in .github/workflows/ci.yml, whose `needs:` list
#      names the jobs the pipeline *means* to be mandatory.
#   2. GitHub branch protection's required-status-check list, which is what
#      actually stops a merge.
#
# Only (2) is enforced. The two agree when "Change Gates" itself is a required
# check: it runs with `if: always()` and fails when any job it needs did not
# succeed, so one entry in (2) enforces all of (1). Required checks beside it
# are only needed for results that other services report.
#
# Before 2026-12-31 "Change Gates" had plain `needs`. GitHub then *skipped* it
# when a job failed, and a skipped required check counts as passed, so making
# it required would have enforced nothing. This script therefore also checks
# that the job runs with `always()`, and that the rest of its `if:` holds for
# pull requests and pushes: `always() && <something false>` is skipped too.
#
# A job that ignores its errors (`continue-on-error: true`, or "advisory" in
# its name) always reports success, so listing it in (2) enforces nothing;
# those are flagged too.
#
# Requires: gh (authenticated), python3.
# Exits 0 when the two lists agree, 1 on drift, 2 on operational failure.

set -euo pipefail

BRANCH="${1:-develop}"
REPO="${REPO:-SmallAIOS/SmallAIOS}"
WORKFLOW=".github/workflows/ci.yml"

command -v gh >/dev/null 2>&1 || { echo "error: gh not found on PATH" >&2; exit 2; }
[ -f "$WORKFLOW" ] || { echo "error: $WORKFLOW not found (run from the repo root)" >&2; exit 2; }

if ! required_json=$(gh api "repos/${REPO}/branches/${BRANCH}/protection" \
        --jq '.required_status_checks.contexts' 2>/dev/null); then
  echo "error: could not read branch protection for ${REPO}@${BRANCH}." >&2
  echo "       Needs a token with admin:repo scope, and the branch must be protected." >&2
  exit 2
fi

WORKFLOW="$WORKFLOW" REQUIRED_JSON="$required_json" BRANCH="$BRANCH" \
  SCRIPTS="$(cd "$(dirname "$0")/../../scripts" && pwd)" python3 <<'PY'
import json, os, re, sys

sys.dont_write_bytecode = True
sys.path.insert(0, os.environ["SCRIPTS"])
import ci_workflow

wf = open(os.environ["WORKFLOW"]).read()
required = set(json.loads(os.environ["REQUIRED_JSON"]) or [])
branch = os.environ["BRANCH"]

try:
    jobs = ci_workflow.read_jobs(wf)
except ci_workflow.WorkflowError as err:
    print(f"error: cannot read the workflow file: {err}", file=sys.stderr)
    sys.exit(2)
gate = jobs.get("change-gates")
if gate is None or not gate.needs:
    print("error: could not find the change-gates job and its `needs:` list", file=sys.stderr)
    sys.exit(2)
needs = [n for n in gate.needs if n in jobs]
try:
    gate_runs_always = all(
        ci_workflow.gate_runs(gate.condition, event, ref)
        for event, ref in (("pull_request", "refs/pull/1/merge"), ("push", f"refs/heads/{branch}")))
except ci_workflow.ConditionError:
    gate_runs_always = False
meta_enforced = gate.name in required

def ignores_errors(job):
    return job.continue_on_error or "advisory" in job.name.lower()

def pattern(name):
    # "Unit Tests (${{ matrix.group }})" stands for one check per matrix entry.
    parts = re.split(r"\$\{\{.*?\}\}", name)
    return re.compile("^" + ".+".join(re.escape(p) for p in parts) + "$")

def jobs_named(check):
    return [j for j in jobs.values() if pattern(j.name).match(check)]

gate_names = {jobs[n].name for n in needs}
not_enforced = [] if (meta_enforced and gate_runs_always) else [
    (n, jobs[n].name) for n in needs if jobs[n].name not in required]
beside_gate = sorted(c for c in required
                     if c != gate.name and c not in gate_names and jobs_named(c))
unknown = sorted(c for c in required if not jobs_named(c))
toothless = sorted(c for c in required if any(ignores_errors(j) for j in jobs_named(c)))

print(f"branch:              {branch}")
print(f"change-gates needs:  {len(needs)}")
print(f"required checks:     {len(required)}")
print(f"'{gate.name}' always runs for pull requests and pushes: {'yes' if gate_runs_always else 'NO'}")
print(f"'{gate.name}' itself required:    {'yes' if meta_enforced else 'NO'}")

if not gate_runs_always:
    print(f"\n'{gate.name}' has `if: {gate.condition}`. It must be `always()`, alone or with a")
    print("condition that holds for pull requests and pushes. Otherwise it is skipped, when a")
    print("job it needs fails or for the whole event, and GitHub counts a skipped required")
    print("check as passed.")
    print("  Fix the job first. Making it required as it is would enforce nothing.")

if not_enforced:
    print(f"\nMeant as mandatory but CANNOT block a merge ({len(not_enforced)}):")
    for jid, disp in not_enforced:
        print(f"  {jid:28} {disp}")
    if gate_runs_always and not meta_enforced:
        print(f"\n  Fix: make '{gate.name}' a required status check on {branch}. First show on a")
        print("  trial pull request with one failing mandatory job that it is red, not skipped.")
        print("  Then all of the above block a merge, without an entry for each.")

if beside_gate:
    print(f"\nRequired, but not needed by change-gates ({len(beside_gate)}):")
    for n in beside_gate:
        print(f"  {n}")
    print("  (Fine when deliberate: they are enforced directly. Listed for review.)")

if unknown:
    print(f"\nRequired, but no job of {os.environ['WORKFLOW']} has this name ({len(unknown)}):")
    for n in unknown:
        print(f"  {n}")
    print("  (Fine for a check that another workflow or service reports. If the job was")
    print("  renamed or removed, the check never arrives and no pull request can merge.)")

if toothless:
    print(f"\nRequired, but the job ignores its errors and always reports green ({len(toothless)}):")
    for n in toothless:
        print(f"  {n}")
    print("  Take them off the required list, or stop ignoring the errors.")

drift = bool(not_enforced or toothless or not gate_runs_always)
print("\n" + ("DRIFT: the two gate lists disagree." if drift
              else "OK: every mandatory job can block a merge, and no required check ignores its errors."))
sys.exit(1 if drift else 0)
PY
