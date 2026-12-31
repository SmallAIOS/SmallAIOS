#!/usr/bin/env python3
"""Judge a report of `cargo semver-checks check-release`.

The exit code of the tool does not say why it failed, so this script reads
the report. For every crate it expects the tool's own lines

    Checking <crate> v... -> v...
     Summary <verdict>
    Finished [...] <crate>

and decides:

  * tool failed   The report has an `error:` line, a crate has no summary,
                  or the exit code and the summaries disagree. Always red:
                  a crate that does not compile was not checked at all.
  * breaking      A summary says "semver requires new major version". Red
                  unless the pull request title announces it with `!`
                  directly in front of the colon (`feat!:`, `fix(net)!:`).
                  A `!` elsewhere in the title does not count.
  * addition      A summary says "semver requires new minor version". Red
                  unless the title is a `feat` or announces a breaking change.
  * clean         Every summary says "no semver update required".

The title comes from the environment variable PR_TITLE (or --title). It is
only compared and printed, never run.

Exit status: 0 accepted, 1 rejected (the reason is printed), 2 usage error.
"""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import argparse
import os
import pathlib
import re
import sys

TYPES = "feat|fix|docs|chore|ci|test|refactor|style|perf|build|revert"
# The same shapes as the job "Semver PR Title Check".
BREAKING_TITLE = re.compile(rf"^({TYPES})(\([a-z0-9_/ -]+\))?!:")
FEAT_TITLE = re.compile(r"^feat(\([a-z0-9_/ -]+\))?!?:")

CHECKING = re.compile(r"^\s*Checking (\S+) v\S+ -> v\S+")
SUMMARY = re.compile(r"^\s*Summary (.+?)\s*$")
FINISHED = re.compile(r"^\s*Finished \[[^\]]*\] (\S+)\s*$")
TOOL_ERROR = re.compile(r"^error(\[E\d+\])?:")
ANSI = re.compile(r"\x1b\[[0-9;]*m")

CLEAN = "no semver update required"
MAJOR = "semver requires new major version"
MINOR = "semver requires new minor version"


def read_summaries(report):
    """Return ({crate: verdict text}, [tool error lines])."""
    summaries, errors = {}, []
    crate, verdict = None, None
    for raw in report.splitlines():
        line = ANSI.sub("", raw)
        if TOOL_ERROR.match(line):
            errors.append(line.strip())
            continue
        match = CHECKING.match(line)
        if match:
            crate, verdict = match.group(1), None
            continue
        match = SUMMARY.match(line)
        if match and crate is not None:
            verdict = match.group(1)
            continue
        match = FINISHED.match(line)
        if match and crate is not None:
            if match.group(1) == crate and verdict is not None:
                summaries[crate] = verdict
            crate, verdict = None, None
    return summaries, errors


def judge(report, exit_code, title, crates):
    """Return (accepted, [messages])."""
    summaries, errors = read_summaries(report)
    messages = []

    missing = [crate for crate in crates if crate not in summaries]
    unknown = sorted(
        crate for crate, verdict in summaries.items()
        if not verdict.startswith((CLEAN, MAJOR, MINOR))
    )
    major = sorted(c for c, v in summaries.items() if v.startswith(MAJOR))
    minor = sorted(c for c, v in summaries.items() if v.startswith(MINOR))

    tool_failed = []
    if errors:
        tool_failed.append("the tool reported: " + errors[0])
    if missing:
        tool_failed.append("no result for: " + ", ".join(missing))
    if unknown:
        tool_failed.append("a summary this script does not know, for: " + ", ".join(unknown))
    if exit_code == 0 and (major or minor):
        tool_failed.append("exit code 0, but a summary asks for a new version")
    if exit_code != 0 and not (major or minor or errors or missing or unknown):
        tool_failed.append(f"exit code {exit_code}, but every summary is clean")
    if tool_failed:
        messages.append("TOOL FAILED: the API was not checked (" + "; ".join(tool_failed) + ").")
        messages.append("A `!` in the title does not help here. Repair the build or the tool run.")
        return False, messages

    for crate in crates:
        messages.append(f"{crate}: {summaries[crate]}")

    announced = bool(BREAKING_TITLE.match(title))
    if major:
        if announced:
            messages.append(
                "BREAKING CHANGE in " + ", ".join(major)
                + ": accepted, the title announces it with `!` in front of the colon."
            )
            return True, messages
        messages.append(
            "BREAKING CHANGE in " + ", ".join(major)
            + ": rejected, the title does not announce it. Take the change back, or put `!`"
            " directly in front of the colon of the title (for example `feat!: rename API`)."
        )
        return False, messages
    if minor:
        if announced or FEAT_TITLE.match(title):
            messages.append("API ADDITION in " + ", ".join(minor) + ": accepted, the title is a `feat`.")
            return True, messages
        messages.append(
            "API ADDITION in " + ", ".join(minor)
            + ": rejected, it needs a `feat` title."
        )
        return False, messages
    messages.append("No API change that needs a new version.")
    return True, messages


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--report", required=True, type=pathlib.Path)
    parser.add_argument("--exit-code", required=True, type=int,
                        help="exit code of cargo semver-checks")
    parser.add_argument("--title", default=None,
                        help="pull request title; default: environment variable PR_TITLE")
    parser.add_argument("crates", nargs="+", help="every crate the tool was asked to check")
    args = parser.parse_args(argv)

    title = args.title if args.title is not None else os.environ.get("PR_TITLE", "")
    try:
        report = args.report.read_text(encoding="utf-8", errors="replace")
    except OSError as error:
        print(f"TOOL FAILED: cannot read the report: {error}")
        return 1
    print(f"Title: {title!r}")
    accepted, messages = judge(report, args.exit_code, title, args.crates)
    for message in messages:
        print(message)
    return 0 if accepted else 1


if __name__ == "__main__":
    sys.exit(main())
