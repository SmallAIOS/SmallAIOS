#!/usr/bin/env python3
"""Run TLC on the TLA+ models of formal/models.toml and judge the result.

A model counts as verified only if TLC ended with status 0 and printed
"Model checking completed. No error has been found." A model that reaches
the time limit is "not verified" and fails the run, like a model with an
error: nothing was proven about it.

The configurations under `tla.must_fail` leave one rule out of a model.
TLC must report a violated invariant for them (exit status 12).

Every .tla file in formal/tla/ must be on the list `models` or under
`not_run`, so a model cannot be forgotten without a word.

TLC runs with `-deadlock`, which switches the deadlock check OFF. The
models are checked for their invariants and properties only.

Usage:
    tla_verify.py --jar tla2tools.jar            run all models
    tla_verify.py --jar tla2tools.jar --only N   run one model
    tla_verify.py --list                         print the model names

The jar may also be given in the environment variable TLA2TOOLS.

Exit status: 0 every model is verified and every must-fail configuration
fails as it must, 1 otherwise, 2 the tools or lists are missing or wrong.
"""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import argparse
import os
import pathlib
import shutil
import subprocess
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[1]
MODELS = "formal/models.toml"
TLA_DIR = "formal/tla"
SUCCESS = "Model checking completed. No error has been found."
INVARIANT_VIOLATED = 12


class ListError(Exception):
    """The list of models is missing or wrong."""


def judge(status, output, timed_out):
    """Return (result, reason); result is verified, failed or not verified."""
    if timed_out:
        return "not verified", "time limit reached"
    if status != 0:
        return "failed", f"TLC ended with status {status}"
    if SUCCESS not in output:
        return "failed", "TLC ended with status 0 but did not report a completed check"
    return "verified", "no error found"


def judge_must_fail(status, timed_out):
    """Return (ok, reason) for a configuration that must violate an invariant."""
    if timed_out:
        return False, "time limit reached before TLC found the violation"
    if status == INVARIANT_VIOLATED:
        return True, "an invariant is violated, as it must be"
    if status == 0:
        return False, "TLC found no error, so the model does not need the rule that was left out"
    return False, f"TLC ended with status {status}, not with a violated invariant (12)"


def load_lists(root):
    """Return (models, must_fail pairs, not_run names) after checking them."""
    path = root / MODELS
    try:
        data = tomllib.loads(path.read_text(encoding="utf-8"))["tla"]
        models = list(data["models"])
    except (OSError, tomllib.TOMLDecodeError, KeyError, TypeError) as error:
        raise ListError(f"cannot read the TLA+ models from {MODELS}: {error}") from error
    must_fail = [(entry.get("model"), entry.get("config")) for entry in data.get("must_fail", [])]
    not_run = dict(data.get("not_run", {}))

    if not models:
        raise ListError(f"{MODELS}: the list of models is empty")
    if len(set(models)) != len(models):
        raise ListError(f"{MODELS}: a model is listed twice")
    directory = root / TLA_DIR
    for name in models:
        for suffix in ("tla", "cfg"):
            if not (directory / f"{name}.{suffix}").is_file():
                raise ListError(f"{MODELS} lists {name}, but {TLA_DIR}/{name}.{suffix} is missing")
    for model, config in must_fail:
        if not model or not config:
            raise ListError(f"{MODELS}: a must_fail entry needs 'model' and 'config'")
        if not (directory / f"{model}.tla").is_file() or not (directory / f"{config}.cfg").is_file():
            raise ListError(f"{MODELS}: must_fail {model}/{config}: file missing in {TLA_DIR}")
    both = sorted(set(models) & set(not_run))
    if both:
        raise ListError(f"{MODELS}: both run and not run: {', '.join(both)}")
    for name, reason in not_run.items():
        if not (directory / f"{name}.tla").is_file():
            raise ListError(f"{MODELS}: not_run names {name}, but there is no such file")
        if not str(reason).strip():
            raise ListError(f"{MODELS}: not_run.{name} needs a reason")
    # TLC of an older run may have left trace files; they are not models.
    on_disk = {path.stem for path in directory.glob("*.tla") if "_TTrace_" not in path.stem}
    forgotten = sorted(on_disk - set(models) - set(not_run))
    if forgotten:
        raise ListError(
            f"{TLA_DIR} has models that are on no list in {MODELS}: {', '.join(forgotten)}"
        )
    return models, must_fail, not_run


def run_tlc(root, jar, model, config, workers, heap, time_limit):
    """Run TLC once; return (status, output, timed_out)."""
    # -noGenerateSpecTE: the trace of an error is printed, and no
    # <model>_TTrace_* files are left beside the models.
    command = [
        "java", f"-Xmx{heap}", "-cp", str(jar), "tlc2.TLC",
        f"{TLA_DIR}/{model}.tla", "-config", f"{TLA_DIR}/{config}.cfg",
        "-workers", workers, "-deadlock", "-noGenerateSpecTE",
    ]
    try:
        done = subprocess.run(
            command, cwd=root, text=True, check=False, timeout=time_limit,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        )
    except subprocess.TimeoutExpired as expired:
        output = expired.stdout or ""
        if isinstance(output, bytes):
            output = output.decode("utf-8", "replace")
        return None, output, True
    return done.returncode, done.stdout, False


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--root", type=pathlib.Path, default=ROOT,
                        help="repository root (for tests)")
    parser.add_argument("--jar", default=os.environ.get("TLA2TOOLS"),
                        help="path of tla2tools.jar; default: $TLA2TOOLS")
    parser.add_argument("--only", help="run this model alone, without the must-fail runs")
    parser.add_argument("--list", action="store_true", help="print the model names and stop")
    parser.add_argument("--time-limit", type=int, default=300,
                        help="seconds for each model; 0 means no limit")
    parser.add_argument("--workers", default="auto")
    parser.add_argument("--heap", default="4g", help="Java heap for TLC, as in -Xmx")
    args = parser.parse_args(argv)

    try:
        models, must_fail, not_run = load_lists(args.root)
    except ListError as error:
        print(f"FAIL: {error}")
        return 2
    if args.list:
        print("\n".join(models))
        return 0
    if args.only:
        if args.only not in models:
            print(f"FAIL: {args.only} is not on the list in {MODELS}")
            return 2
        models, must_fail = [args.only], []
    if shutil.which("java") is None:
        print("FAIL: the program 'java' is not installed")
        return 2
    if not args.jar or not pathlib.Path(args.jar).is_file():
        print(f"FAIL: no tla2tools.jar at {args.jar!r}; give --jar or set TLA2TOOLS")
        return 2
    jar = pathlib.Path(args.jar).resolve()
    time_limit = args.time_limit or None

    verified, failed, unfinished = [], [], []
    for model in models:
        print(f"=== Verifying {model} ===", flush=True)
        status, output, timed_out = run_tlc(
            args.root, jar, model, model, args.workers, args.heap, time_limit)
        print(output, end="")
        result, reason = judge(status, output, timed_out)
        print(f"--> {model}: {result} ({reason})", flush=True)
        {"verified": verified, "failed": failed, "not verified": unfinished}[result].append(model)

    wrong = []
    for model, config in must_fail:
        status, output, timed_out = run_tlc(
            args.root, jar, model, config, args.workers, args.heap, time_limit)
        ok, reason = judge_must_fail(status, timed_out)
        print(f"--> {config} (must fail): {'OK' if ok else 'FAIL'} ({reason})", flush=True)
        if not ok:
            print(output, end="")
            wrong.append(config)

    print()
    print("=== TLA+ Summary ===")
    print(f"Verified ({len(verified)} of {len(models)}): {', '.join(verified) or 'none'}")
    print(f"Failed ({len(failed)}): {', '.join(failed) or 'none'}")
    print(f"Not verified, time limit ({len(unfinished)}): {', '.join(unfinished) or 'none'}")
    if must_fail:
        print(f"Must-fail configurations that did not fail as they must ({len(wrong)}): "
              f"{', '.join(wrong) or 'none'}")
    if not args.only:
        print(f"Not run ({len(not_run)}): {', '.join(sorted(not_run)) or 'none'}")
    print("The deadlock check is switched off (-deadlock) for every model.")
    if failed or unfinished or wrong:
        print("FAIL: not every model is verified.")
        return 1
    print(f"All {len(models)} TLA+ models verified.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
