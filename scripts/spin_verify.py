#!/usr/bin/env python3
"""Run the SPIN models and judge what the verifier printed.

`./pan` ends with status 0 even when it finds an error, so the exit code
proves nothing. A model counts as verified only if the verifier ran to the
end, printed `errors: 0`, and did not print "Search not completed".

Every .pml file in the folders of formal/models.toml is run. The outcome
is compared with formal/known-failures.toml; see that file for the rules.
The run fails when the two differ in any way.

Usage:
    spin_verify.py                 run all models
    spin_verify.py --only NAME     run one model (no comparison of the rest)

Exit status: 0 the outcome is exactly what the list says, 1 it is not,
2 the tools are missing or the lists cannot be read.
"""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import argparse
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[1]
MODELS = "formal/models.toml"
KNOWN_FAILURES = "formal/known-failures.toml"
RESULTS = ("verified", "error", "unfinished", "broken")
ERRORS = re.compile(r"\berrors:\s*(\d+)")
CLAIMS = re.compile(r"the model contains (\d+) never claims")
USED_CLAIM = re.compile(r"defaults to -N (\w+)")


class ListError(Exception):
    """A list file is missing or wrong."""


def judge(generated, compiled, pan_status, pan_output, timed_out):
    """Return (result, reason) for one model.

    generated, compiled: the verifier source was written, and compiled.
    pan_status: exit status of the verifier, None if it did not run.
    """
    if not generated:
        return "broken", "spin could not generate a verifier"
    if not compiled:
        return "broken", "the verifier does not compile"
    if timed_out:
        return "unfinished", "time limit reached"
    found = ERRORS.findall(pan_output)
    if pan_status != 0:
        if found and int(found[-1]) > 0:
            return "error", f"errors: {found[-1]}"
        return "broken", f"the verifier ended with status {pan_status}"
    if not found:
        return "broken", "the verifier printed no `errors:` line"
    errors = int(found[-1])
    if errors > 0:
        return "error", f"errors: {errors}"
    if "Search not completed" in pan_output:
        return "unfinished", "search not completed (time, memory or depth limit)"
    return "verified", "errors: 0, search completed"


def compare(results, known):
    """Compare outcomes with the list of known failures.

    results: {model: (result, reason)}; known: {model: expected result}.
    Return the problems as a list of messages; empty means they agree.
    """
    problems = []
    for model, (result, reason) in sorted(results.items()):
        expected = known.get(model)
        if expected is None:
            if result != "verified":
                problems.append(
                    f"{model}: {result} ({reason}), and it is not in {KNOWN_FAILURES}"
                )
        elif result == "verified":
            problems.append(
                f"{model}: passes now. Remove its entry from {KNOWN_FAILURES}"
            )
        elif result != expected:
            problems.append(
                f"{model}: the list says '{expected}', the run says '{result}' ({reason})"
            )
    for model in sorted(set(known) - set(results)):
        problems.append(f"{model}: listed in {KNOWN_FAILURES}, but there is no such model")
    return problems


def load_known(path):
    """Return {model: expected result} from the list of known failures."""
    try:
        data = tomllib.loads(path.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError) as error:
        raise ListError(f"cannot read {path}: {error}") from error
    known = {}
    for entry in data.get("spin", []):
        model = entry.get("model")
        result = entry.get("result")
        if not model or model in known:
            raise ListError(f"{path}: an entry has no model, or {model} is there twice")
        if result not in RESULTS[1:]:
            raise ListError(f"{path}: {model}: result must be one of {', '.join(RESULTS[1:])}")
        for key in ("reason", "change"):
            if not str(entry.get(key, "")).strip():
                raise ListError(f"{path}: {model}: '{key}' is missing")
        known[model] = result
    return known


def find_models(root):
    """Return {name: path} for every .pml file in the listed folders."""
    try:
        data = tomllib.loads((root / MODELS).read_text(encoding="utf-8"))
        folders = data["spin"]["folders"]
    except (OSError, tomllib.TOMLDecodeError, KeyError) as error:
        raise ListError(f"cannot read the SPIN folders from {MODELS}: {error}") from error
    models = {}
    for folder in folders:
        if not (root / folder).is_dir():
            raise ListError(f"{MODELS}: no folder {folder}")
        for path in sorted((root / folder).glob("*.pml")):
            if path.stem in models:
                raise ListError(f"two models are named {path.stem}")
            models[path.stem] = path
    return models


def run_model(path, time_limit, memory_mb):
    """Generate, compile and run the verifier of one model; return judge()'s answer."""
    with tempfile.TemporaryDirectory(prefix="spin-verify-") as work:
        shutil.copy(path, work)
        generate = subprocess.run(
            ["spin", "-a", path.name], cwd=work, text=True, check=False,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        )
        print(generate.stdout, end="")
        generated = generate.returncode == 0 and (pathlib.Path(work) / "pan.c").is_file()
        if not generated:
            return judge(False, False, None, "", False)
        match = CLAIMS.search(generate.stdout)
        if match:
            used = USED_CLAIM.search(generate.stdout)
            print(f"NOTE: only one of the {match.group(1)} claims of this model is checked"
                  + (f": {used.group(1)}" if used else ""))
        build = subprocess.run(
            ["cc", f"-DMEMLIM={memory_mb}", "-DVECTORSZ=4096", "-o", "pan", "pan.c"],
            cwd=work, text=True, check=False,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        )
        if build.returncode != 0:
            print(build.stdout, end="")
            return judge(True, False, None, "", False)
        try:
            pan = subprocess.run(
                ["./pan", "-a"], cwd=work, text=True, check=False, timeout=time_limit,
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            )
        except subprocess.TimeoutExpired as expired:
            output = expired.stdout or ""
            if isinstance(output, bytes):
                output = output.decode("utf-8", "replace")
            print(output, end="")
            return judge(True, True, None, output, True)
        print(pan.stdout, end="")
        return judge(True, True, pan.returncode, pan.stdout, False)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--root", type=pathlib.Path, default=ROOT,
                        help="repository root (for tests)")
    parser.add_argument("--only", help="run this model alone")
    parser.add_argument("--time-limit", type=int, default=300, help="seconds for each model")
    parser.add_argument("--memory-mb", type=int, default=1024, help="memory for each search")
    args = parser.parse_args(argv)

    try:
        models = find_models(args.root)
        known = load_known(args.root / KNOWN_FAILURES)
    except ListError as error:
        print(f"FAIL: {error}")
        return 2
    for tool in ("spin", "cc"):
        if shutil.which(tool) is None:
            print(f"FAIL: the program '{tool}' is not installed")
            return 2
    if args.only:
        if args.only not in models:
            print(f"FAIL: no model named {args.only}")
            return 2
        models = {args.only: models[args.only]}
        known = {name: result for name, result in known.items() if name == args.only}
    if not models:
        print("FAIL: no models found")
        return 2

    results = {}
    for name, path in models.items():
        print(f"=== Verifying {name} ===", flush=True)
        results[name] = run_model(path, args.time_limit, args.memory_mb)
        print(f"--> {name}: {results[name][0]} ({results[name][1]})", flush=True)

    problems = compare(results, known)
    verified = [name for name, (result, _) in results.items() if result == "verified"]
    failing = [name for name, (result, _) in results.items() if result != "verified"]
    print()
    print("=== SPIN Summary ===")
    print(f"Verified ({len(verified)}): {', '.join(verified) or 'none'}")
    print(f"Not verified ({len(failing)}): "
          + (", ".join(f"{name} [{results[name][0]}]" for name in failing) or "none"))
    print(f"Known failures listed in {KNOWN_FAILURES}: {len(known)}")
    if problems:
        print(f"FAIL: {len(problems)} difference(s) between the run and the list:")
        for problem in problems:
            print(f"  {problem}")
        return 1
    if failing:
        print("The models that are not verified are exactly the listed ones. "
              "They are NOT proven; the list names the change that will repair them.")
    else:
        print("All models verified.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
