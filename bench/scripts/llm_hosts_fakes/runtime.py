#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""A made-up container runtime for test_llm_hosts.py.

Answers the few `docker` calls that llm_hosts.py makes. Its state is in the
directory named by FAKE_RUNTIME_DIR:

    calls.jsonl        every call, one list of arguments per line
    settings.json      optional: {"version_error": "...", "runtimes": {...},
                       "run_error": "...", "stop_seconds": 1.5,
                       "version": "..."}
    sessions.jsonl     per call: whether it ran in its caller's session, and so
                       would get the terminal's Ctrl-C as well
    images.json        {"name@sha256:...": {"RepoDigests": [...], "Size": N}}
    containers/NAME    process id of a "container"; NAME.log is its output

`run` starts host.py with the container's command.
"""

import json
import os
import pathlib
import signal
import subprocess
import sys
import time

STATE = pathlib.Path(os.environ["FAKE_RUNTIME_DIR"])
HOST = pathlib.Path(__file__).resolve().parent / "host.py"


def read(name, default):
    try:
        return json.loads((STATE / name).read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return default


def process_of(name):
    try:
        return int((STATE / "containers" / name).read_text())
    except (OSError, ValueError):
        return None


def alive(pid):
    try:
        return pathlib.Path("/proc/{}/stat".format(pid)).read_text().rsplit(")", 1)[1].split()[0] != "Z"
    except (OSError, IndexError):
        return False


def end(pid):
    try:
        os.kill(pid, signal.SIGKILL)
    except OSError:
        pass


def main(words):
    with open(STATE / "calls.jsonl", "a", encoding="utf-8") as log:
        log.write(json.dumps(words) + "\n")
    with open(STATE / "sessions.jsonl", "a", encoding="utf-8") as log:
        log.write(json.dumps([words[0], os.getsid(0) == os.getsid(os.getppid())]) + "\n")
    settings = read("settings.json", {})
    verb, name = words[0], words[-1]
    if verb == "version":
        if settings.get("version_error"):
            sys.exit(settings["version_error"])
        print(settings.get("version", "27.5.1"))
    elif verb == "info":
        if "Runtimes" in words[2]:
            print(json.dumps(settings.get("runtimes", {"nvidia": {}, "runc": {}})))
        else:
            print(STATE)
    elif words[:2] == ["image", "inspect"]:
        image = read("images.json", {}).get(name)
        if image is None:
            sys.exit("Error response from daemon: No such image")
        print(json.dumps(image))
    elif verb == "run":
        if settings.get("run_error"):
            sys.exit(settings["run_error"])
        name = words[words.index("--name") + 1]
        at = next(index for index, word in enumerate(words) if "@sha256:" in word)
        (STATE / "containers").mkdir(exist_ok=True)
        with open(STATE / "containers" / (name + ".log"), "w", encoding="utf-8") as output:
            host = subprocess.Popen(
                [sys.executable, str(HOST), *words[at + 1:]], stdout=output, stderr=output,
                stdin=subprocess.DEVNULL, start_new_session=True,
            )
        (STATE / "containers" / name).write_text(str(host.pid))
        print("c0ffee" + name)
    elif verb in ("inspect", "logs", "kill", "stop", "rm"):
        pid = process_of(name)
        if pid is None:
            sys.exit("Error response from daemon: No such container: " + name)
        if verb == "inspect":
            print("true" if alive(pid) else "false")
        elif verb == "logs":
            print((STATE / "containers" / (name + ".log")).read_text(encoding="utf-8"))
        else:
            if verb in ("stop", "kill"):
                time.sleep(settings.get("stop_seconds", 0))
            end(pid)
            if verb == "rm":
                (STATE / "containers" / name).unlink()
    else:
        sys.exit("the made-up runtime does not know: " + verb)


if __name__ == "__main__":
    main(sys.argv[1:])
