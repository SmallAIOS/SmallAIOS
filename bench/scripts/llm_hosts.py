#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Measure an LLM host on the Jetson Orin NX's own Linux, to set it beside SmallAIOS.

    llm_hosts.py setups                      list the setups and what each still lacks
    llm_hosts.py check [SETUP] [--record]    look at the board; say whether a host may start
    llm_hosts.py plan SETUP                  print the command and the request; start nothing
    llm_hosts.py run SETUP                   check, start the host, measure, stop it
    llm_hosts.py serial SETUP LOG [LOG ...]  result file from serial logs of the bare board
    llm_hosts.py tables [DIRECTORY]          tables of the result page, on standard output

Method and reasons: openspec/changes/llm-host-comparison-v1/design.md. Pins, options
and setups: bench/configs/llm-hosts.json.

What it does to the board. It reads system files, asks the container runtime
about itself and its images, and for `run` starts ONE container from a pinned
image and stops and removes that container again. It changes no clock, no power
mode, no package and no system file. It never calls sudo and asks for no
password. It never fetches an image or a model: what is missing it names, and
stops. It writes only below its result directory (--out).

When no host starts. `run` starts nothing if the power mode is not one of 10W,
15W, 25W (so not in 40W, MAXN, MAXN_SUPER or a mode it does not know), if the
module's input current or the chip's temperature cannot be read, if disk or
memory are short, if the runtime, the image or a model file is missing, or if
the image or a file has another checksum than the pinned one, if a model file
is a link that leaves the model directory, or if a model's own directory holds
a file that is not pinned (README.md, LICENSE, .gitattributes, *.sig and .cache
apart).
A voltage or current of zero or less counts as not readable.

When a running host is stopped. Every second the script reads voltage and
current of VDD_IN and the temperatures. It stops the host at once when the
current passes 4.8 A, the chip reaches 85 C, the module has drawn more than
25 W for 5 seconds, one of these can no longer be read, or the power mode's
status file names another mode than at the check. If the looks themselves
fail, the host is stopped as well. The limits and the second between two
looks are built in; the config file can lower them and cannot raise them.
Ctrl-C stops the host and still writes the result; a second Ctrl-C changes
nothing. Only `kill -9` of the script leaves a host running unwatched.

The memory's rate needs root rights, which the script does not have. The owner
starts a logger in a second terminal, and the script reads its file (--logger):

    sudo tegrastats --interval 1000 --logfile FILE

Without it the memory rate is "not measured", and setting B is not run.

Result file, one per setup, <out>/<setup>.json:

    format      1
    setup       name in the config file
    system      "llama.cpp", "vLLM" or "SmallAIOS"; version; path (GPU, CPU, threads)
    status      "ok", "failed" (wrong answer or a broken run), "stopped" (a limit),
                "refused" (nothing was started); reason says why
    host        image with checksum, its size, command, environment, request options
    model       name, data type, and size and checksum of each file
    question    name, prompt tokens, answer limit, checksum of the reference file
    setting     "0" as found, "A" 25 W mode, "B" near SmallAIOS's clocks
    board       what `check` saw before the start
    runs        one entry per request; the first is the warm-up, "counted": false
      status    "ok", "differs by rounding", "failed", "stopped", "not counted"
      tokens    the answer's token ids, the end token included
      first_difference   position of the first token unlike the reference, or null
      engine    times from inside the engine: prompt_tokens, prompt_ms,
                answer_tokens, answer_steps, answer_ms, prompt_rate, answer_rate;
                or "missing" with the reason
      client    the same, taken by this script over HTTP; "missing" for the bare board
      seen      rates of GPU, memory and CPU at each look during the run, highest
                temperature, current and power, GPU load, signs of throttling;
                for the bare board also CPU cores and GPU units in use
      log_sha256  bare board only: checksum of the serial log the run was read from
    looks       one row per second while the host ran

A result of the bare board has no host, board, limits and looks: its log holds
what the kernel printed and nothing about Linux. `serial` reads the kernel's
report lines. SETUP says which answer of the boot is read: the CPU's alone
("Answer tokens", "Prompt: N tokens in M ms", "Answer: N tokens, S steps in
M ms") or the one with the matrix products on the GPU ("GPU answer tokens",
"... prompt N tokens in M ms, ...; answer S steps in M ms"). The kernel does
not print the end token; it is counted when the line with the end's reason
says the model ended the answer. For the GPU's answer the clocks are those of
the kernel's last look before the answer and its first look after it.
The kernel prints whole milliseconds, cut off, and beside them a rate that it
rounds from its finer counter. `serial` checks that each printed rate fits its
count and its time, and keeps it as prompt_rate_printed and
answer_rate_printed; `tables` shows those. A log in which they do not fit, as
when the line lost a digit on its way, gives a failed run. So does an answer
with the GPU after which the kernel does not say that its GPU step is done.
    simulated   true if the script ran against made-up system files (its own test)

Speeds. prompt_rate is prompt tokens divided by the time until the first answer
token is known. answer_rate is the answer tokens after the first, the end token
included, divided by the time between the first and the last. Both are
calculated here from counts and milliseconds. A rate printed by an engine is not
used: llama.cpp divides 8 tokens by the time of 7 steps.

A result file holds no host name, user name, address, serial number or home
path. `run`, `serial` and `tables` refuse a file that does. A host or user name
that is a word of the public config or of this script, such as "nvidia", is
not taken for one: it is in every result.

Python 3.10 or newer, standard library only.
"""

import argparse
import datetime
import getpass
import glob
import hashlib
import http.client
import json
import os
import pathlib
import re
import secrets
import shutil
import signal
import socket
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import traceback

FORMAT = 1
REPO = pathlib.Path(__file__).resolve().parents[2]
CONFIG = REPO / "bench/configs/llm-hosts.json"
OUT = REPO / "docs/benchmarks/data/llm-hosts-orin-nx"

# The limits of the spec (llm-engine-comparison, "Load stays within the board's
# supply and cooling"). The config file can only be stricter. A later change
# raises them, with measured power and the owner's decision.
MODES_ALLOWED = frozenset({"10W", "15W", "25W"})
CURRENT_MA_MAX = 4800
POWER_MW_MAX = 25000
POWER_OVER_SECONDS = 5
LOOK_SECONDS_MAX = 1
TEMPERATURE_MC_MAX = 85000
RUNS_COUNTED_MIN = 5
BOOTS_MIN = 3
EQUAL_CLOCKS = 0.05

NOT_MEASURED = "not measured"
ALL_CORES = "<cores online>"
NO_NETWORK = "none: no network driver"

# Real container runtimes. The script's own test, with its made-up system
# files, is never let near one of them.
REAL_RUNTIMES = ("docker", "podman", "nerdctl")
# Files of a model's page, and of a download tool, that no host reads.
NOT_OF_THE_MODEL = frozenset({"README.md", "LICENSE", ".gitattributes"})
# IBM's signature beside a model file, as its page has it.
NOT_OF_THE_MODEL_ENDINGS = (".sig",)
NOT_OF_THE_MODEL_FOLDERS = frozenset({".cache"})
# Words of the public files of this repository: the config and this script.
# A host or user name that is one of them tells nothing about the machine.
PUBLIC_WORDS = ""

# What the script may ask of the container runtime, and nothing else.
RUNTIME_CALLS = frozenset({"version", "info", "image", "run", "inspect", "logs", "kill", "stop", "rm"})
OWN_ONLY = frozenset({"inspect", "logs", "kill", "stop", "rm"})


class Refusal(Exception):
    """Nothing was started, and this says why."""


class HostGone(Exception):
    """The host no longer answers."""


# --------------------------------------------------------------------------
# The board: reading only
# --------------------------------------------------------------------------


class Board:
    """Reads system files. Has no way to write one.

    With LLM_HOSTS_TEST_ROOT set, all files come from below that directory
    and the container runtime is the program named in LLM_HOSTS_TEST_RUNTIME,
    never the real one. Results made that way are marked "simulated".
    """

    def __init__(self):
        root = os.environ.get("LLM_HOSTS_TEST_ROOT")
        self.simulated = root is not None
        self.root = root.rstrip("/") if root else ""
        self.seen = {}

    def read(self, path):
        """The file's text, or None if it cannot be read."""
        try:
            with open(self.root + path, encoding="utf-8", errors="replace") as handle:
                text = handle.read()
        except OSError:
            return None
        self.seen.setdefault(path, text)
        return text

    def number(self, path):
        text = self.read(path)
        try:
            return int(text.strip())
        except (AttributeError, ValueError):
            return None

    def glob(self, patterns):
        """Paths of the first pattern that matches anything."""
        for pattern in [patterns] if isinstance(patterns, str) else patterns:
            found = sorted(glob.glob(self.root + pattern))
            if found:
                return [path[len(self.root):] for path in found]
        return []

    def power_mode_tool(self, path):
        """Output of `nvpmodel -q`, which only reports. None if it cannot run."""
        program = self.root + path
        if not os.access(program, os.X_OK):
            return None
        try:
            done = subprocess.run(
                [program, "-q"], capture_output=True, text=True, timeout=10,
                stdin=subprocess.DEVNULL, check=False,
            )
        except (OSError, subprocess.SubprocessError):
            return None
        return done.stdout if done.returncode == 0 else None

    def disk_free(self, *paths):
        """The least free space of the file systems that hold `paths`, in bytes."""
        if self.simulated:
            return self.number("/test/disk_free_bytes")
        free = []
        for path in filter(None, paths):
            while not os.path.isdir(path) and os.path.dirname(path) != path:
                path = os.path.dirname(path)
            try:
                free.append(shutil.disk_usage(path).free)
            except OSError:
                pass
        return min(free, default=None)


def limits(config):
    """The config's limits, none of them looser than the built-in ones."""
    given = config.get("limits", {})

    def stricter(name, built_in):
        value = given.get(name, built_in)
        if not isinstance(value, (int, float)) or isinstance(value, bool) or value <= 0:
            return built_in
        return min(value, built_in)

    allowed = {str(mode).upper() for mode in given.get("modes_allowed", MODES_ALLOWED)}
    return {
        "modes_allowed": sorted(allowed & MODES_ALLOWED),
        "modes_refused": {k.upper(): v for k, v in given.get("modes_refused", {}).items()},
        "current_ma_max": stricter("current_ma_max", CURRENT_MA_MAX),
        "power_mw_max": stricter("power_mw_max", POWER_MW_MAX),
        "power_over_seconds": stricter("power_over_seconds", POWER_OVER_SECONDS),
        "temperature_mc_max": stricter("temperature_mc_max", TEMPERATURE_MC_MAX),
        # How often the limits are looked at is a limit as well.
        "look_seconds": stricter("look_seconds", LOOK_SECONDS_MAX),
        "logger_max_age_seconds": given.get("logger_max_age_seconds", 5),
        "memory_free_mb_min": given.get("memory_free_mb_min", 4096),
        "disk_reserve_gb": given.get("disk_reserve_gb", 2),
        "runs_counted": max(int(given.get("runs_counted", RUNS_COUNTED_MIN)), RUNS_COUNTED_MIN),
        "start_timeout_seconds": given.get("start_timeout_seconds", 300),
        "request_timeout_seconds": given.get("request_timeout_seconds", 300),
    }


def l4t_version(board, files):
    text = board.read(files["l4t_release"]) or ""
    found = re.search(r"R(\d+)\s*\(release\),\s*REVISION:\s*([0-9.]+)", text)
    return "{}.{}".format(found.group(1), found.group(2)) if found else None


def power_modes(board, files):
    """The board's list of power modes: number and name."""
    table = board.read(files["power_modes"]) or ""
    return {
        int(number): name
        for number, name in re.findall(r"<\s*POWER_MODEL\s+ID=(\d+)\s+NAME=([^\s>]+)\s*>", table)
    }


def power_mode_in_status_file(board, files, modes=None):
    """The mode that the status file names. None if it cannot be read.

    Two small files and no program: cheap enough to look at every second.
    """
    modes = power_modes(board, files) if modes is None else modes
    status = re.search(r"pmode:\s*0*(\d+)", board.read(files["power_mode_now"]) or "")
    if not status:
        return None
    return modes.get(int(status.group(1)), "mode {} of an unknown list".format(int(status.group(1))))


def power_mode(board, files):
    """The power mode by every way there is to read it, and the list of modes."""
    modes = power_modes(board, files)
    names = {}
    status = power_mode_in_status_file(board, files, modes)
    if status:
        names["status file"] = status
    told = re.search(r"NV Power Mode:\s*(\S+)", board.power_mode_tool(files["power_mode_tool"]) or "")
    if told:
        names["nvpmodel -q"] = told.group(1)
    distinct = {name.upper() for name in names.values()}
    return {
        "name": next(iter(names.values())) if len(distinct) == 1 else None,
        "read_from": names,
        "modes": [modes[number] for number in sorted(modes)],
    }


def refusal_for_mode(mode, limit):
    """Why no host may start in this power mode, or None if one may."""
    if len({name.upper() for name in mode["read_from"].values()}) > 1:
        told = ", ".join("{}: {}".format(k, v) for k, v in sorted(mode["read_from"].items()))
        return "the power mode is unknown: two ways to read it disagree ({})".format(told)
    name = mode["name"]
    if name is None:
        return "the power mode is unknown: it cannot be read"
    key = name.upper()
    if key in limit["modes_allowed"]:
        return None
    if key in limit["modes_refused"]:
        return "the board is in the {} mode ({}); a host starts only in {}".format(
            name, limit["modes_refused"][key], ", ".join(limit["modes_allowed"]))
    return "the board is in the mode '{}', which is unknown here; a host starts only in {}".format(
        name, ", ".join(limit["modes_allowed"]))


def input_power(board, files):
    """Voltage in mV and current in mA at the module's input. None for what cannot be read."""
    for label in board.glob(files["sensor_labels"]):
        if (board.read(label) or "").strip() != files["sensor_name"]:
            continue
        found = re.search(r"^(.*)/in(\d+)_label$", label)
        if found:
            folder, channel = found.groups()
            return (reading(board.number("{}/in{}_input".format(folder, channel))),
                    reading(board.number("{}/curr{}_input".format(folder, channel))))
    return None, None


def reading(value):
    """A voltage or current of a module that runs is above zero. Anything else is no reading."""
    return value if value is not None and value > 0 else None


def temperatures(board, files):
    """Each zone's temperature in thousandths of a degree. Zones that are off are left out."""
    zones = {}
    for path in board.glob(files["temperatures"]):
        value = board.number(path)
        if value is None or value <= -40000:
            continue
        kind = (board.read(path[: -len("temp")] + "type") or "").strip() or path
        zones[kind] = max(value, zones.get(kind, value))
    return zones


def throttle_state(board, files):
    """Counters and cooling states that rise when the board slows itself down. None: not readable."""
    state = {}
    for path in board.glob(files["throttle_counters"]):
        value = board.number(path)
        if value is not None:
            state[path.rsplit("/", 1)[-1]] = value
    for path in board.glob(files["cooling_states"]):
        kind = (board.read(path[: -len("cur_state")] + "type") or "").strip()
        value = board.number(path)
        if value is not None and "fan" not in kind.lower():
            state["cooling {} {}".format(path.split("/")[-2], kind)] = value
    return state or None


def gpu_state(board, files):
    folder = (board.glob(files["gpu_rate"]) or [None])[0]
    load = (board.glob(files["gpu_load"]) or [None])[0]
    mask_file = (board.glob(files["gpu_units_off"]) or [None])[0]
    mask = board.number(mask_file) if mask_file else None
    units = files.get("gpu_units", 4)
    return {
        "hz": board.number(folder + "/cur_freq") if folder else None,
        "hz_max": board.number(folder + "/max_freq") if folder else None,
        "hz_min": board.number(folder + "/min_freq") if folder else None,
        "load_per_mille": board.number(load) if load else None,
        "units_off_mask": mask,
        # Inferred: one bit of the mask per unit that is switched off.
        "units_in_use": None if mask is None else units - bin(mask & ((1 << units) - 1)).count("1"),
    }


def cpu_state(board, files):
    online = (board.read(files["cpus_online"]) or "").strip()
    count = 0
    for part in filter(None, online.split(",")):
        first, _, last = part.partition("-")
        try:
            count += int(last or first) - int(first) + 1
        except ValueError:
            count = 0
            break
    rates = [board.number(path) for path in board.glob(files["cpu_rate"])]
    highest = [board.number(path) for path in board.glob(files["cpu_rate_max"])]
    return {
        "online": count or None,
        "khz": [rate for rate in rates if rate is not None],
        "khz_max": max((rate for rate in highest if rate is not None), default=None),
    }


def memory_rate(logger, max_age):
    """The memory's rate in MHz from the owner's logger, or the reason there is none."""
    if not logger:
        return None, "no logger file was given"
    try:
        age = time.time() - os.stat(logger).st_mtime
        with open(logger, "rb") as handle:
            handle.seek(0, os.SEEK_END)
            handle.seek(max(0, handle.tell() - 8192))
            lines = handle.read().decode("utf-8", "replace").splitlines()
    except OSError:
        return None, "the logger's file is missing"
    if age > max_age:
        return None, "the logger's file is old: last written {:.0f} s ago".format(age)
    for line in reversed(lines):
        found = re.search(r"EMC_FREQ\s+\d+%@(\d+)", line)
        if found:
            return int(found.group(1)), None
    return None, "the logger's file has no memory rate (was the logger started with sudo?)"


def memory_free_mb(board, files):
    found = re.search(r"^MemAvailable:\s*(\d+)\s*kB", board.read(files["memory"]) or "", re.M)
    return int(found.group(1)) // 1024 if found else None


def look(board, config, logger):
    """One look at power, heat and rates. Reads only."""
    files = config["system_files"]
    millivolt, milliamp = input_power(board, files)
    zones = temperatures(board, files)
    gpu = gpu_state(board, files)
    cpu = cpu_state(board, files)
    rate, why = memory_rate(logger, limits(config)["logger_max_age_seconds"])
    return {
        "time": time.monotonic(),
        "millivolt": millivolt,
        "milliamp": milliamp,
        "milliwatt": None if None in (millivolt, milliamp) else millivolt * milliamp // 1000,
        "temperature_mc": max(zones.values(), default=None),
        "gpu_hz": gpu["hz"],
        "gpu_load": gpu["load_per_mille"],
        "cpu_khz": max(cpu["khz"], default=None),
        "memory_mhz": rate,
        "memory_why": why,
        "throttle": throttle_state(board, files),
        "power_mode": power_mode_in_status_file(board, files),
    }


class Limits:
    """Decides from one look after another whether the host must stop."""

    def __init__(self, limit, mode=None):
        """`mode`: the power mode that `check` allowed, as the status file named it.

        With it, a mode that changes while the host runs stops the host.
        """
        self.limit = limit
        self.mode = mode
        self.over_since = None

    def passed(self, seen):
        """The reason to stop now, or None."""
        limit = self.limit
        if self.mode is not None and seen.get("power_mode") != self.mode:
            return "the power mode changed from {} to {}".format(self.mode, seen.get("power_mode") or "unknown")
        if reading(seen["milliamp"]) is None or reading(seen["millivolt"]) is None:
            return "the module's input current or voltage can no longer be read"
        if seen["temperature_mc"] is None:
            return "the chip's temperature can no longer be read"
        if seen["milliamp"] > limit["current_ma_max"]:
            return "input current {:.2f} A, above {:.1f} A".format(
                seen["milliamp"] / 1000, limit["current_ma_max"] / 1000)
        if seen["temperature_mc"] >= limit["temperature_mc_max"]:
            return "chip at {:.1f} C, limit {:.0f} C".format(
                seen["temperature_mc"] / 1000, limit["temperature_mc_max"] / 1000)
        if seen["milliwatt"] > limit["power_mw_max"]:
            if self.over_since is None:
                self.over_since = seen["time"]
            if seen["time"] - self.over_since >= limit["power_over_seconds"]:
                return "module drew {:.1f} W, above {:.0f} W for {:g} s".format(
                    seen["milliwatt"] / 1000, limit["power_mw_max"] / 1000, limit["power_over_seconds"])
        else:
            self.over_since = None
        return None


# --------------------------------------------------------------------------
# The container runtime: one container of our own
# --------------------------------------------------------------------------


class Runtime:
    def __init__(self, board):
        if board.simulated:
            self.program = os.environ.get("LLM_HOSTS_TEST_RUNTIME")
            real = {os.path.realpath(found) for found in map(shutil.which, REAL_RUNTIMES) if found}
            if self.program and (os.path.basename(self.program) in REAL_RUNTIMES
                                 or os.path.basename(os.path.realpath(self.program)) in REAL_RUNTIMES
                                 or os.path.realpath(self.program) in real):
                raise Refusal("made-up system files are never used with a real container runtime: "
                              "LLM_HOSTS_TEST_ROOT is for the script's own test")
        else:
            self.program = shutil.which("docker")
        self.own = None
        self.root = ""

    def call(self, *words, timeout=60):
        """Runs the runtime with `words`. Refuses a call that is not on the list."""
        if not self.program:
            raise Refusal("no container runtime: `docker` was not found")
        if words[0] not in RUNTIME_CALLS or (words[0] == "image" and words[1] != "inspect"):
            raise AssertionError("not a call this script makes: {}".format(words[0]))
        if words[0] in OWN_ONLY and (self.own is None or words[-1] != self.own):
            raise AssertionError("`{}` is only for the container this script started".format(words[0]))
        try:
            # A session of its own: Ctrl-C at the terminal reaches this script
            # alone, and a `stop` under way is not killed by it.
            done = subprocess.run(
                [self.program, *words], capture_output=True, text=True, timeout=timeout,
                stdin=subprocess.DEVNULL, check=False, start_new_session=True,
            )
        except (OSError, subprocess.SubprocessError) as error:
            return 1, "", type(error).__name__
        return done.returncode, done.stdout.strip(), done.stderr.strip()

    def about(self):
        """Server version and whether NVIDIA's runtime is there, or why not."""
        code, version, error = self.call("version", "--format", "{{.Server.Version}}")
        if code != 0 or not version:
            hint = "permission denied" in error.lower() and (
                ": this user may not start containers. The owner decides whether to allow it; "
                "the script does not use sudo") or ""
            raise Refusal("the container runtime does not answer" + hint)
        code, runtimes, _ = self.call("info", "--format", "{{json .Runtimes}}")
        _, self.root, _ = self.call("info", "--format", "{{.DockerRootDir}}")
        return {"version": version, "nvidia": code == 0 and '"nvidia"' in runtimes}

    def image(self, pinned):
        """Size of the image on the board if it is the pinned one. Refusal otherwise."""
        code, text, _ = self.call("image", "inspect", "--format", "{{json .}}", pinned)
        if code != 0:
            raise Refusal(
                "the image is not on the board: {}. The script fetches nothing; "
                "the owner may run `docker pull {}`".format(pinned, pinned))
        try:
            about = json.loads(text)
        except ValueError:
            raise Refusal("the runtime's answer about the image cannot be read") from None
        if pinned not in (about.get("RepoDigests") or []):
            raise Refusal("the image on the board has another checksum than the pinned {}".format(pinned))
        return about.get("Size")

    def running(self):
        code, text, _ = self.call("inspect", "--format", "{{.State.Running}}", self.own)
        return code == 0 and text == "true"

    def end(self, fast=False):
        """Stops and removes our container. Returns whether it is gone."""
        if self.own is None:
            return True
        self.call("kill" if fast else "stop", self.own)
        self.call("rm", "--force", self.own)
        code, _, _ = self.call("inspect", "--format", "{{.State.Running}}", self.own)
        return code != 0


# --------------------------------------------------------------------------
# Config, setups, checks before a start
# --------------------------------------------------------------------------


def load_config(path):
    with open(path, encoding="utf-8") as handle:
        config = json.load(handle)
    if config.get("format") != FORMAT:
        raise Refusal("{} is not a config of format {}".format(os.path.basename(str(path)), FORMAT))
    for key, value in config.get("system_files", {}).items():
        for pattern in value if isinstance(value, list) else [value]:
            if key != "about" and isinstance(pattern, str) and key != "sensor_name" and (
                    not pattern.startswith("/") or ".." in pattern.split("/")):
                raise Refusal("system file '{}' of the config is no whole path, or has '..' in it: {}".format(
                    key, pattern))
    return config


def load_question(config, name):
    question = config["questions"][name]
    if not question.get("reference"):
        raise Refusal(question.get("missing", "question '{}' has no reference".format(name)))
    path = pathlib.Path(question["reference"])
    path = path if path.is_absolute() else REPO / path
    try:
        raw = path.read_bytes()
        reference = json.loads(raw)
    except (OSError, ValueError):
        raise Refusal("the reference file of question '{}' cannot be read".format(name)) from None
    return {
        "name": name,
        "prompt_ids": reference["prompt_ids"],
        "answer_ids": reference["generated_ids"],
        # Written by granite_reference.py for the recorded question. Without both,
        # no answer "differs by rounding": every difference fails the run.
        "step_top_logits": reference.get("step_top_logits"),
        "rounding_margin": reference.get("rounding_margin"),
        "rule": question["rule"],
        "end_token": question["end_token"],
        "max_new_tokens": question["max_new_tokens"],
        "mark": question.get("mark", ""),
        "reference_sha256": hashlib.sha256(raw).hexdigest(),
    }


def setup_of(config, name):
    try:
        return config["setups"][name]
    except KeyError:
        raise Refusal("no setup '{}'. `setups` lists them".format(name)) from None


def file_refusal(path, pinned):
    """Why the file is not the pinned one, or None."""
    if not pinned.get("bytes") or not (pinned.get("sha256") or pinned.get("git_blob")):
        return "has no pinned checksum yet"
    try:
        size = os.path.getsize(path)
        if size != pinned["bytes"]:
            return "has {} bytes, pinned are {}".format(size, pinned["bytes"])
        kind = "sha256" if pinned.get("sha256") else "git_blob"
        digest = hashlib.sha256() if kind == "sha256" else hashlib.sha1(b"blob %d\0" % size)
        with open(path, "rb") as handle:
            for block in iter(lambda: handle.read(1 << 20), b""):
                digest.update(block)
    except OSError:
        return "is missing or cannot be read"
    if digest.hexdigest() != pinned[kind]:
        return "has another checksum than the pinned one"
    return None


def model_refusals(models, model):
    """Why the host may not be given this model from this directory. Empty if it may."""
    if models is None:
        return ["no model directory was given (--models)"]
    if ":" in os.path.abspath(models):
        # The runtime reads "<directory>:/models:ro"; a ':' would make other words of it.
        return ["the model directory (--models) has a ':' in its path"]
    refusals = []
    inside = os.path.realpath(models)
    for relative, pinned in sorted(model["files"].items()):
        path = os.path.join(models, relative)
        if os.path.exists(path) and os.path.commonpath([inside, os.path.realpath(path)]) != inside:
            # The host sees the directory alone, so it would not get the file that was checked.
            refusals.append("model file {} is a link that leaves the model directory".format(relative))
            continue
        why = file_refusal(path, pinned)
        if why:
            refusals.append("model file {} {}".format(relative, why))
    # A host that is given a directory reads what it finds there. So a
    # directory of pinned files holds nothing else.
    for top in sorted({relative.split("/")[0] for relative in model["files"] if "/" in relative}):
        for folder, folders, names in os.walk(os.path.join(models, top)):
            below = os.path.relpath(folder, models)
            links = [name for name in folders if os.path.islink(os.path.join(folder, name))]
            folders[:] = [name for name in folders if name not in NOT_OF_THE_MODEL_FOLDERS and name not in links]
            for name in sorted(names + links):
                relative = "{}/{}".format(below, name)
                if (relative not in model["files"] and name not in NOT_OF_THE_MODEL
                        and not name.endswith(NOT_OF_THE_MODEL_ENDINGS)):
                    refusals.append("file {} is beside the model's files and is not pinned; "
                                    "the host would read it unchecked".format(relative))
    return refusals


def board_report(board, config, logger):
    """What `check` sees, and the reasons why no host may start at all."""
    files = config["system_files"]
    limit = limits(config)
    refusals = []
    mode = power_mode(board, files)
    refusals.append(refusal_for_mode(mode, limit))
    millivolt, milliamp = input_power(board, files)
    if milliamp is None or millivolt is None:
        refusals.append("the module's input current or voltage ({}) cannot be read".format(files["sensor_name"]))
    zones = temperatures(board, files)
    if not zones:
        refusals.append("the chip's temperature cannot be read")
    seen = look(board, config, logger)
    if not refusals[1:]:
        refusals.append(Limits(limit).passed(seen))
    available = memory_free_mb(board, files)
    if available is None or available < limit["memory_free_mb_min"]:
        refusals.append("too little free memory: {} MB, {} MB are needed".format(
            "unknown" if available is None else available, limit["memory_free_mb_min"]))
    report = {
        "l4t": l4t_version(board, files) or "unknown",
        "power_mode": mode["name"] or "unknown",
        "power_mode_read_from": mode["read_from"],
        "power_modes": mode["modes"],
        "input_millivolt": millivolt,
        "input_milliamp": milliamp,
        "temperature_c": {kind: value / 1000 for kind, value in sorted(zones.items())},
        "gpu": gpu_state(board, files),
        "cpu": cpu_state(board, files),
        "memory_mhz": seen["memory_mhz"] if seen["memory_mhz"] is not None else NOT_MEASURED,
        "memory_mhz_why": seen["memory_why"],
        "memory_free_mb": available,
        "throttle": seen["throttle"] if seen["throttle"] is not None else NOT_MEASURED,
    }
    return report, [reason for reason in refusals if reason]


def setup_report(board, config, name, models, out, runtime, report):
    """Adds what one setup needs to the report. Returns the reasons why it may not start."""
    setup = setup_of(config, name)
    limit = limits(config)
    refusals = []
    if setup.get("serial"):
        raise Refusal("'{}' is measured on the bare board: use `serial` with its log".format(name))
    host = config["hosts"][setup["host"]]
    setting = config["settings"][setup["setting"]]
    allowed = {mode.upper() for mode in setting["modes"]}
    if report["power_mode"].upper() in limit["modes_allowed"] and report["power_mode"].upper() not in allowed:
        refusals.append("setting {} needs the mode {}, the board is in {}. The owner changes modes, not the script".format(
            setup["setting"], " or ".join(setting["modes"]), report["power_mode"]))
    if setting.get("missing"):
        refusals.append("setting {}: {}".format(setup["setting"], setting["missing"]))
    if setting.get("needs_memory_rate") and report["memory_mhz"] == NOT_MEASURED:
        refusals.append("setting {} needs the memory rate, which is not measured: {}".format(
            setup["setting"], report["memory_mhz_why"]))
    differences = []
    expected = setting.get("expected", {})
    actual = {
        "cpus_online": report["cpu"]["online"], "cpu_khz_max": report["cpu"]["khz_max"],
        "gpu_hz_max": report["gpu"]["hz_max"], "gpu_units": report["gpu"]["units_in_use"],
    }
    for key, value in actual.items():
        if expected.get(key) is not None and value != expected[key]:
            differences.append("{} is {}, the setting expects {}".format(
                key, NOT_MEASURED if value is None else value, expected[key]))
    report["setting_differences"] = differences
    try:
        load_question(config, setup["question"])
    except Refusal as error:
        refusals.append(str(error))

    image_bytes = None
    try:
        report["runtime"] = runtime.about()
        if not report["runtime"]["nvidia"]:
            refusals.append("the container runtime has no NVIDIA support")
        image_bytes = runtime.image(host["image"])
    except Refusal as error:
        refusals.append(str(error))
    report["image_bytes"] = image_bytes

    free = board.disk_free(os.path.abspath(out), runtime.root)
    need = limit["disk_reserve_gb"] if image_bytes else host["disk_needed_gb_before_download"]
    report["disk_free_gb"] = None if free is None else round(free / 1e9, 1)
    if free is None or free < need * 1e9:
        refusals.append("too little disk: {} GB free, {} GB are needed{}".format(
            "unknown" if free is None else report["disk_free_gb"], need,
            "" if image_bytes else " before the image is fetched"))

    return refusals + model_refusals(models, config["models"][setup["model"]])


def host_command(config, name, cpus_online):
    """Arguments for the runtime after the container's name, and the request options."""
    setup = setup_of(config, name)
    host = config["hosts"][setup["host"]]
    model = config["models"][setup["model"]]
    question = config["questions"][setup["question"]]
    threads = setup.get("threads")
    if threads == "all":
        threads = cpus_online or ALL_CORES
    values = {"port": host["port"], "model": model["name"], "threads": threads,
              "max_new_tokens": question["max_new_tokens"]}

    def fill(item):
        if isinstance(item, str) and item.startswith("{") and item.endswith("}"):
            return values[item[1:-1]]
        return item.format(**values) if isinstance(item, str) else item

    command = [str(fill(word)) for word in host["command"] + host.get("command_" + setup["device"], [])]
    request = {key: fill(value) for key, value in host["request"].items()}
    return command, request


def path_name(setup, cpus_online):
    if setup["device"] == "gpu":
        return "GPU"
    threads = setup.get("threads")
    if threads == "all":
        return "CPU, all {} cores".format(cpus_online or "")
    return "CPU, {} thread{}".format(threads, "" if threads == 1 else "s")


# --------------------------------------------------------------------------
# The client
# --------------------------------------------------------------------------


def fetch(port, path, timeout=5):
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
    try:
        connection.request("GET", path)
        answer = connection.getresponse()
        return answer.status, answer.read().decode("utf-8", "replace")
    finally:
        connection.close()


def listening(port):
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as probe:
        probe.settimeout(1)
        return probe.connect_ex(("127.0.0.1", port)) == 0


def event_llama(event):
    """Tokens of one event of llama.cpp's /completion, and what its last event tells."""
    last = None
    if event.get("stop"):
        last = {"ended": event.get("stop_type") == "eos" or bool(event.get("stopped_eos")),
                "timings": event.get("timings")}
    return [token for token in event.get("tokens") or [] if isinstance(token, int)], last


def event_vllm(event):
    """Tokens of one event of vLLM's /v1/completions."""
    tokens, last = [], None
    for choice in event.get("choices") or []:
        ids = choice.get("token_ids")
        if ids is None:
            named = (choice.get("logprobs") or {}).get("tokens") or []
            ids = [int(word[9:]) for word in named if isinstance(word, str) and word[:9] == "token_id:"]
        tokens += [token for token in ids if isinstance(token, int)]
        if choice.get("finish_reason"):
            last = {"ended": choice["finish_reason"] == "stop", "timings": None}
    return tokens, last


def vllm_counters(port):
    """Sums of vLLM's counters that tell one request's times."""
    wanted = {
        "vllm:request_prefill_time_seconds_sum": "prefill_s",
        "vllm:request_decode_time_seconds_sum": "decode_s",
        "vllm:request_prefill_time_seconds_count": "requests",
        "vllm:prompt_tokens_total": "prompt_tokens",
        "vllm:generation_tokens_total": "answer_tokens",
    }
    try:
        status, text = fetch(port, "/metrics")
    except (OSError, http.client.HTTPException):
        return None
    sums = {}
    for line in text.splitlines() if status == 200 else []:
        found = re.match(r"^([A-Za-z_:]+)(?:\{[^}]*\})?\s+([0-9.eE+-]+)\s*$", line)
        if found and found.group(1) in wanted:
            key = wanted[found.group(1)]
            sums[key] = sums.get(key, 0.0) + float(found.group(2))
    return sums if len(sums) == len(wanted) else None


def ask(api, port, prompt_ids, request, end_token, timeout):
    """Sends the prompt's token ids, and takes a time at every token that comes back."""
    body = dict(request, prompt=prompt_ids)
    path, parse = ("/completion", event_llama) if api == "llama.cpp" else ("/v1/completions", event_vllm)
    before = vllm_counters(port) if api == "vllm" else None
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
    tokens, times, last, first_event_tokens = [], [], None, 0
    try:
        data = json.dumps(body).encode()
        sent = time.perf_counter()
        connection.request("POST", path, data, {"Content-Type": "application/json"})
        answer = connection.getresponse()
        if answer.status != 200:
            raise HostGone("the host answered {} to the request".format(answer.status))
        for raw in answer:
            line = raw.strip()
            if not line.startswith(b"data:") or line[5:].strip() == b"[DONE]":
                continue
            now = time.perf_counter()
            # An event without a token, as some servers send before they have
            # worked on the prompt, ends no time.
            found, ended = parse(json.loads(line[5:]))
            if found and not tokens:
                first_event_tokens = len(found)
            tokens += found
            times += [now] * len(found)
            if ended:
                last = dict(ended, time=now)
    except (OSError, ValueError, http.client.HTTPException) as error:
        raise HostGone("the request broke off: {}".format(type(error).__name__)) from None
    finally:
        connection.close()
    if last is None:
        raise HostGone("the answer ended without a last event")

    end = "none"
    if tokens and tokens[-1] == end_token:
        end = "sent"
    elif last["ended"]:
        # The host stopped at the end token without sending its id. It was
        # calculated like any other, so it counts, at the time of the last event.
        tokens.append(end_token)
        times.append(last["time"])
        end = "implied by the stop reason"
    out = {"tokens": tokens, "end_token": end, "client": {"missing": "the host sent no token ids"},
           "engine": {"missing": "the host gave no times of its own"}}
    if not tokens:
        return out
    steps = len(tokens) - max(first_event_tokens, 1)
    out["client"] = timing("this script, over HTTP on 127.0.0.1", len(prompt_ids),
                           (times[0] - sent) * 1000, len(tokens), steps, (times[-1] - times[0]) * 1000)
    if api == "llama.cpp" and isinstance(last["timings"], dict):
        out["engine"] = engine_llama(last["timings"], len(prompt_ids), len(tokens))
    elif api == "vllm":
        out["engine"] = engine_vllm(port, before, len(prompt_ids), len(tokens), out["client"])
    return out


def rate(count, milliseconds):
    if not count or not milliseconds or milliseconds <= 0:
        return None
    return round(count * 1000 / milliseconds, 3)


def timing(source, prompt_tokens, prompt_ms, answer_tokens, steps, answer_ms):
    return {
        "source": source,
        "prompt_tokens": prompt_tokens,
        "prompt_ms": round(prompt_ms, 3),
        "answer_tokens": answer_tokens,
        "answer_steps": steps,
        "answer_ms": round(answer_ms, 3),
        "prompt_rate": rate(prompt_tokens, prompt_ms),
        "answer_rate": rate(steps, answer_ms),
    }


def engine_llama(timings, prompt_tokens, answer_tokens):
    """llama.cpp's own times, with rates from its counts and milliseconds, not from its rates."""
    try:
        prompt_n, prompt_ms = int(timings["prompt_n"]), float(timings["prompt_ms"])
        predicted_n, predicted_ms = int(timings["predicted_n"]), float(timings["predicted_ms"])
    except (KeyError, TypeError, ValueError):
        return {"missing": "the host's times cannot be read"}
    if prompt_n != prompt_tokens:
        return {"missing": "the engine worked on {} prompt tokens, {} were sent "
                           "(an earlier prompt reused, or a token added)".format(prompt_n, prompt_tokens),
                "broken": True}
    if predicted_n != answer_tokens:
        return {"missing": "the engine counts {} answer tokens, the client {}".format(predicted_n, answer_tokens)}
    # Its clock for the answer starts at the first token, which it also counts.
    return timing("timings of /completion", prompt_n, prompt_ms, predicted_n, predicted_n - 1, predicted_ms)


def engine_vllm(port, before, prompt_tokens, answer_tokens, client):
    after = None
    for _ in range(40):
        after = vllm_counters(port)
        if before is None or after is None or after["requests"] > before["requests"]:
            break
        time.sleep(0.05)
    if before is None or after is None:
        return {"missing": "the host's /metrics has no prefill and decode times"}
    delta = {key: after[key] - before[key] for key in after}
    if round(delta["requests"]) != 1:
        return {"missing": "/metrics shows {} requests in this time, not 1".format(round(delta["requests"]))}
    if round(delta["prompt_tokens"]) != prompt_tokens:
        return {"missing": "the engine worked on {} prompt tokens, {} were sent".format(
            round(delta["prompt_tokens"]), prompt_tokens), "broken": True}
    if round(delta["answer_tokens"]) != answer_tokens:
        return {"missing": "the engine counts {} answer tokens, the client {}".format(
            round(delta["answer_tokens"]), answer_tokens)}
    prefill_ms, decode_ms = delta["prefill_s"] * 1000, delta["decode_s"] * 1000
    if prefill_ms > client["prompt_ms"] + 5 or decode_ms > client["answer_ms"] + 5:
        return {"missing": "the engine's times ({:.1f} and {:.1f} ms) are longer than the client's".format(
            prefill_ms, decode_ms)}
    return timing("/metrics, difference before and after the request",
                  prompt_tokens, prefill_ms, answer_tokens, answer_tokens - 1, decode_ms)


def judge(tokens, question):
    """Whether the answer counts: status, first difference, reason."""
    reference = question["answer_ids"]
    first = next((at for at in range(min(len(tokens), len(reference))) if tokens[at] != reference[at]), None)
    if first is None and len(tokens) != len(reference):
        first = min(len(tokens), len(reference))
    if question["rule"] == "position":
        if len(tokens) != len(reference):
            return "failed", first, "the answer has {} tokens, the reference {}".format(len(tokens), len(reference))
        return "ok", first, "" if first is None else "same as the reference for {} tokens".format(first)
    if first is None:
        return "ok", None, ""
    top, margin = question.get("step_top_logits"), question.get("rounding_margin")
    if top and margin is not None and first < len(top) and first < len(tokens) and len(top[first]) >= 2:
        best, second = top[first][0], top[first][1]
        if (best["id"] == reference[first] and second["id"] == tokens[first]
                and best["logit"] - second["logit"] < margin):
            return "differs by rounding", first, (
                "token {} is the reference's second choice, {:.3f} below the first, margin {}".format(
                    first, best["logit"] - second["logit"], margin))
    got = tokens[first] if first < len(tokens) else "nothing"
    want = reference[first] if first < len(reference) else "nothing"
    return "failed", first, "token {} is {}, the reference has {}".format(first, got, want)


# --------------------------------------------------------------------------
# run
# --------------------------------------------------------------------------


class Monitor(threading.Thread):
    """Looks every second, and stops the host itself when a limit is passed."""

    def __init__(self, board, config, logger, limit, interval, stop_host, mode=None):
        super().__init__(daemon=True)
        self.board, self.config, self.logger = board, config, logger
        self.interval, self.stop_host = interval, stop_host
        self.limits = Limits(limit, mode)
        self.looks = []
        self.stopped_for = None
        self.armed = False
        self.done = threading.Event()

    def look_now(self):
        """A look outside the rhythm, where one run ends and the next begins."""
        seen = look(self.board, self.config, self.logger)
        self.looks.append(seen)
        return seen["time"]

    def run(self):
        gone, broken = True, False
        while not self.done.is_set():
            try:
                seen = look(self.board, self.config, self.logger)
                self.looks.append(seen)
                reason = self.limits.passed(seen)
            except Exception as error:  # pylint: disable=broad-except
                # A host that nobody watches must not go on. Whatever went
                # wrong here, it ends the run.
                traceback.print_exc()
                reason, broken = "the looks at power and heat failed ({})".format(type(error).__name__), True
            if reason and self.stopped_for is None:
                self.stopped_for = reason
                gone = False
            if not gone and self.armed:
                # Again at every look until the host is gone: one failed call
                # of the runtime must not leave it running above a limit.
                gone = bool(self.stop_host())
            if broken and (gone or not self.armed):
                return
            self.done.wait(self.interval)

    def between(self, start, end):
        """The looks of one run, from the look at its start to the look at its end."""
        return sorted((seen for seen in self.looks if start <= seen["time"] <= end), key=lambda seen: seen["time"])


def risen(baseline, looks):
    """Signs of throttling in the looks of one run. None if there is nothing to read.

    An event counter counts if it rose during the run, a cooling state if it
    is higher than before the host was started.
    """
    if baseline["throttle"] is None or not looks:
        return None
    names = set()
    for seen in looks:
        for name, value in (seen["throttle"] or {}).items():
            first = baseline if name.startswith("cooling ") else looks[0]
            if value > (first["throttle"] or {}).get(name, value):
                names.add(name)
    return sorted(names)


def seen_in(looks, baseline):
    """What the looks during one run showed."""
    def values(key, scale):
        found = sorted({seen[key] for seen in looks if seen[key] is not None})
        return [round(value / scale, 1) for value in found] or NOT_MEASURED

    def highest(key, scale):
        found = [seen[key] for seen in looks if seen[key] is not None]
        return round(max(found) / scale, 2) if found else NOT_MEASURED

    rose = risen(baseline, looks)
    return {
        "looks": len(looks),
        "gpu_mhz": values("gpu_hz", 1e6),
        "memory_mhz": values("memory_mhz", 1),
        "cpu_mhz": values("cpu_khz", 1e3),
        "temperature_c_max": highest("temperature_mc", 1000),
        "current_a_max": highest("milliamp", 1000),
        "power_w_max": highest("milliwatt", 1000),
        "gpu_load_per_mille_max": highest("gpu_load", 1),
        "throttle": NOT_MEASURED if rose is None else (", ".join(rose) or "none"),
    }


def private_parts(text):
    """What in a result would tell who or where: a list of findings, empty if none."""
    found = []
    for pattern, what in (
        (r"/(?:home|Users)/[^/\s\"]+", "a home path"),
        (r"/root(?:/|\b)", "root's home path"),
        (r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+\.[A-Za-z]{2,}", "an e-mail address"),
        (r"\"(?:hostname|host_name|user|username|user_name|serial|serial_number|mac|address)\"\s*:", "a field for a name or number"),
        (r"\b(?:[0-9A-Fa-f]{2}:){5}[0-9A-Fa-f]{2}\b", "a hardware address"),
        # The host listens on 127.0.0.1; any other address is somebody's.
        (r"(?<![0-9.])(?!127\.0\.0\.1(?![0-9.])|0\.0\.0\.0(?![0-9.]))(?:[0-9]{1,3}\.){3}[0-9]{1,3}(?![0-9.])",
         "a network address"),
    ):
        hit = re.search(pattern, text)
        if hit:
            found.append("{} ({})".format(what, hit.group(0)[:40]))
    names = {"host name": socket.gethostname().split(".")[0]}
    try:
        names["user name"] = getpass.getuser()
    except (KeyError, OSError):
        pass
    for what, name in names.items():
        # A name of one or two letters would be found in every file; its home
        # path is found above. A name that is a word of the public config or
        # of this script ("nvidia" is a usual user name on a Jetson, and part
        # of every image's name) is in every result and tells nothing.
        word = r"(?<![A-Za-z0-9]){}(?![A-Za-z0-9])".format(re.escape(name))
        if len(name) >= 3 and re.search(word, text, re.I) and not re.search(word, PUBLIC_WORDS, re.I):
            found.append("this machine's {}".format(what))
    return found


def write_file(folder, name, text):
    """Writes <folder>/<name>. A link at that place is replaced and never written through."""
    os.makedirs(folder, exist_ok=True)
    handle, part = tempfile.mkstemp(dir=folder, prefix=".part-")
    with os.fdopen(handle, "w", encoding="utf-8") as file:
        file.write(text)
    target = os.path.join(folder, name)
    os.replace(part, target)
    return target


def write_result(out, name, result):
    """Writes <out>/<name>.json, and only there."""
    text = json.dumps(result, indent=1, sort_keys=True) + "\n"
    found = private_parts(text)
    if found:
        raise Refusal("the result would hold {}; nothing was written".format(", ".join(found)))
    if os.sep in name or name.startswith("."):
        raise AssertionError("a result's name is no path")
    return write_file(out, name, text)


def today():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d")


def close_runs(result, monitor, baseline, setup):
    """Adds to each run what the looks showed while it ran, and what follows from that."""
    for run in result["runs"]:
        window = run.pop("window", None)
        if window is None or baseline is None:
            continue
        run["seen"] = seen_in(monitor.between(*window), baseline)
        if run["status"] not in ("ok", "differs by rounding"):
            continue
        load = run["seen"]["gpu_load_per_mille_max"]
        if run["seen"]["throttle"] not in ("none", NOT_MEASURED):
            run["status"], run["reason"] = "not counted", "throttled: {} rose".format(run["seen"]["throttle"])
        elif setup["device"] == "cpu" and load != 0:
            run["status"], run["reason"] = "failed", "a CPU run, but the GPU's load was {}".format(load)


def cmd_run(args, config):
    board = Board()
    runtime = Runtime(board)
    limit = limits(config)
    name = args.setup
    setup = setup_of(config, name)
    if os.path.exists(os.path.join(args.out, name + ".json")):
        raise Refusal("there is a result for '{}' already. Move it away first; no run is overwritten".format(name))

    report, refusals = board_report(board, config, args.logger)
    refusals += setup_report(board, config, name, args.models, args.out, runtime, report)
    host = config["hosts"][setup["host"]]
    if not refusals and listening(host["port"]):
        refusals.append("something already listens on 127.0.0.1:{}; it is not ours, and is left alone".format(host["port"]))
    if refusals:
        raise Refusal("no host is started:\n  - " + "\n  - ".join(refusals))

    question = load_question(config, setup["question"])
    model = config["models"][setup["model"]]
    command, request = host_command(config, name, report["cpu"]["online"])
    if ALL_CORES in command:
        raise Refusal("no host is started: the number of cores online cannot be read")
    result = {
        "format": FORMAT, "setup": name, "simulated": board.simulated, "date": today(),
        "system": host["name"], "version": host["version"],
        "path": path_name(setup, report["cpu"]["online"]),
        "host": {"image": host["image"], "image_bytes": report["image_bytes"], "command": command,
                 "environment": host["environment"], "request": request},
        "model": {"name": model["name"], "dtype": model["dtype"], "source": model["source"],
                  "files": model["files"]},
        "question": dict({key: question[key] for key in
                          ("name", "max_new_tokens", "rule", "mark", "reference_sha256")},
                         prompt_tokens=len(question["prompt_ids"])),
        "setting": {"name": setup["setting"], "about": config["settings"][setup["setting"]]["name"],
                    "mark": config["settings"][setup["setting"]].get("mark", "")},
        "board": report, "limits": {key: limit[key] for key in (
            "current_ma_max", "power_mw_max", "power_over_seconds", "temperature_mc_max")},
        "status": "failed", "reason": "", "runs": [],
    }
    # Before anything runs: a result that could not be written is a run lost.
    found = private_parts(json.dumps(result))
    if found:
        raise Refusal("no host is started: the result would hold {}".format(", ".join(found)))

    interval = limit["look_seconds"]
    if board.simulated and os.environ.get("LLM_HOSTS_TEST_INTERVAL"):
        # The script's own test does not wait whole seconds.
        interval = float(os.environ["LLM_HOSTS_TEST_INTERVAL"])
        limit = dict(limit, power_over_seconds=limit["power_over_seconds"] * interval)
    runtime.own = "llm-hosts-{}-{}".format(os.getpid(), secrets.token_hex(4))
    watched = report["power_mode_read_from"].get("status file")
    if watched is None:
        print("note: the power mode's status file cannot be read, so a change of mode during the run "
              "would not be seen", flush=True)
    for difference in report.get("setting_differences", []):
        print("note: the board is not as setting {} says: {}. The table will say so".format(
            setup["setting"], difference), flush=True)
    monitor = Monitor(board, config, args.logger, limit, interval, lambda: runtime.end(fast=True), watched)

    def interrupted(signum, _frame):
        raise KeyboardInterrupt("signal {}".format(signum))

    for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(number, interrupted)

    started, baseline, failure = False, None, None
    try:
        monitor.start()
        while not monitor.looks:
            time.sleep(0.01)
        baseline = monitor.looks[0]
        if monitor.stopped_for:
            raise Refusal("no host is started: " + monitor.stopped_for)
        words = ["run", "--detach", "--pull", "never", "--name", runtime.own, "--runtime", "nvidia",
                 "--network", "host", "--volume", os.path.abspath(args.models) + ":/models:ro"]
        for key, value in sorted(host["environment"].items()):
            words += ["--env", "{}={}".format(key, value)]
        begun = time.perf_counter()
        monitor.armed = True
        started = True
        code, _, error = runtime.call(*words, host["image"], *command, timeout=120)
        if code != 0:
            # The runtime's words may name the machine: to the terminal, not into the result.
            print(error, file=sys.stderr)
            raise HostGone("the runtime did not start the host; it said why on the terminal")
        print("started {} as {}; waiting until it answers".format(host["name"], runtime.own), flush=True)
        deadline = time.monotonic() + limit["start_timeout_seconds"]
        while True:
            if monitor.stopped_for:
                raise HostGone(monitor.stopped_for)
            try:
                if fetch(host["port"], host["health"])[0] == 200:
                    break
            except (OSError, http.client.HTTPException):
                pass
            if not runtime.running():
                raise HostGone("the host died before it answered")
            if time.monotonic() > deadline:
                raise HostGone("the host did not answer within {} s".format(limit["start_timeout_seconds"]))
            time.sleep(min(1, interval))

        # One request after the other, without a pause: a pause would let
        # Linux lower the clocks between them. One look in between, which
        # ends one run and begins the next.
        end = monitor.look_now()
        for index in range(1 + max(args.runs, limit["runs_counted"])):
            run = {"counted": index > 0, "status": "failed", "reason": ""}
            result["runs"].append(run)
            start = end
            try:
                answer = ask(host["api"], host["port"], question["prompt_ids"], request,
                             question["end_token"], limit["request_timeout_seconds"])
            except HostGone as error:
                run["window"] = (start, monitor.look_now())
                if monitor.stopped_for:
                    run["status"], run["reason"] = "stopped", monitor.stopped_for
                else:
                    run["reason"] = str(error) if runtime.running() else "the host died during the request"
                raise HostGone(run["reason"]) from None
            end = monitor.look_now()
            run["window"] = (start, end)
            if index == 0:
                result["start_to_first_token_ms"] = round(
                    (time.perf_counter() - begun) * 1000 - answer["client"].get("answer_ms", 0))
            run.update(answer)
            run["status"], run["first_difference"], run["reason"] = judge(answer["tokens"], question)
            if answer["engine"].get("broken"):
                run["status"], run["reason"] = "failed", answer["engine"]["missing"]
            elif "missing" in answer["client"]:
                run["status"], run["reason"] = "failed", answer["client"]["missing"]
            if monitor.stopped_for:
                run["status"], run["reason"] = "stopped", monitor.stopped_for
                raise HostGone(monitor.stopped_for)
    except HostGone as error:
        failure = ("stopped" if monitor.stopped_for else "failed", str(error))
    except KeyboardInterrupt as error:
        failure = ("failed", "interrupted: {}".format(error or "by the keyboard"))
    finally:
        # From here on the host is stopped and the result written, whatever
        # else is asked: a second Ctrl-C must not leave the host running.
        for number in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
            signal.signal(number, signal.SIG_IGN)
        gone = True
        if started:
            code, log, more = runtime.call("logs", "--tail", "400", runtime.own)
            gone = runtime.end()
            if code == 0 and (log or more):
                # Not a result: it may name the machine. It is not committed.
                write_file(args.out, name + ".host.log", log + "\n" + more + "\n")
            if not gone:
                print("THE HOST COULD NOT BE REMOVED. Its container is {}; stop it by hand".format(runtime.own),
                      file=sys.stderr)
        monitor.done.set()
        monitor.join(timeout=10)
    close_runs(result, monitor, baseline, setup)
    result["host_removed"] = gone
    bad = [run for run in result["runs"] if run["counted"] and run["status"] == "failed"]
    if failure:
        result["status"], result["reason"] = failure
    elif bad:
        result["status"], result["reason"] = "failed", bad[0]["reason"]
    else:
        result["status"] = "ok"
    for index, run in enumerate(result["runs"]):
        print("  run {}: {}{}".format(index, run["status"], run["reason"] and " (" + run["reason"] + ")"))
    columns = ["time", "milliamp", "millivolt", "temperature_mc", "gpu_hz", "memory_mhz", "cpu_khz", "gpu_load"]
    zero = monitor.looks[0]["time"] if monitor.looks else 0
    result["looks"] = {"columns": columns, "rows": [
        [round(seen["time"] - zero, 2)] + [seen[key] for key in columns[1:]] for seen in monitor.looks]}
    written = write_result(args.out, name + ".json", result)
    print("{}: {}{}".format(name, result["status"], result["reason"] and ", " + result["reason"]))
    print("result: {}".format(os.path.relpath(written)))
    return 0 if result["status"] == "ok" and gone else 2


# --------------------------------------------------------------------------
# check, plan, setups
# --------------------------------------------------------------------------


def show(report, indent="  "):
    for key, value in report.items():
        if isinstance(value, dict):
            print("{}{}:".format(indent, key))
            show(value, indent + "  ")
        else:
            print("{}{}: {}".format(indent, key, NOT_MEASURED if value is None else value))


NO_COPIES = re.compile(r"all rights reserved|strictly prohibited|proprietary", re.I)
EXTRACT = ("# Extract of {}. The file's notice forbids copies, so only the lines that\n"
           "# llm_hosts.py reads are kept: the modes' numbers and names, and the default.\n")


def text_for_record(path, text, files):
    """What `check --record` may keep of a system file. None: nothing.

    A record is made to be committed. A file whose notice forbids copies is
    not kept; of the list of power modes the lines that this script reads
    are, which are names and numbers and none of the file's own text.
    """
    if not NO_COPIES.search(text):
        return text
    if path != files["power_modes"]:
        return None
    lines = re.findall(r"^<\s*(?:POWER_MODEL\s+ID=\d+\s+NAME=[^\s>]+|PM_CONFIG\s+DEFAULT=\d+)\s*>[ \t]*$", text, re.M)
    return EXTRACT.format(path) + "".join(line.rstrip() + "\n" for line in lines)


def cmd_check(args, config):
    board = Board()
    report, refusals = board_report(board, config, args.logger)
    if args.setup:
        refusals += setup_report(board, config, args.setup, args.models, args.out, Runtime(board), report)
    else:
        runtime = Runtime(board)
        try:
            report["runtime"] = runtime.about()
        except Refusal as error:
            report["runtime"] = "missing: {}".format(error)
        free = board.disk_free(os.path.abspath(args.out), runtime.root)
        report["disk_free_gb"] = None if free is None else round(free / 1e9, 1)
        report["images"] = {}
        for key, host in config["hosts"].items():
            try:
                report["images"][key] = "on the board, {} bytes".format(runtime.image(host["image"]))
            except Refusal as error:
                report["images"][key] = "missing: {}".format(error)
    print("Board, as read just now (nothing was changed):")
    show(report)
    if args.record:
        folder = os.path.join(args.out, "check-" + datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%SZ"))
        if os.path.lexists(folder):
            raise Refusal("there is a record of this second already; nothing is written into it")
        kept = 0
        for path, text in sorted(board.seen.items()):
            if private_parts(text):
                print("  not recorded, it may name the machine: {}".format(path))
                continue
            text = text_for_record(path, text, config["system_files"])
            if text is None:
                print("  not recorded, its notice forbids copies: {}".format(path))
                continue
            target = os.path.normpath(os.path.join(folder, "files", path.lstrip("/")))
            if os.path.commonpath([os.path.join(folder, "files"), target]) != os.path.join(folder, "files"):
                raise AssertionError("a system file's record is below the record's directory")
            write_file(os.path.dirname(target), os.path.basename(target), text)
            kept += 1
        write_result(folder, "report.json", {"format": FORMAT, "report": report, "refusals": refusals})
        print("recorded the report and {} system files as read, below {}".format(kept, os.path.relpath(folder)))
    if refusals:
        print("\nNo host would be started:")
        for reason in refusals:
            print("  - " + reason)
        return 1
    print("\nA host may start{}.".format(" for " + args.setup if args.setup else
                                         ", as far as the board goes. `check SETUP` also looks at image and model"))
    return 0


def cmd_plan(args, config):
    setup = setup_of(config, args.setup)
    if setup.get("serial"):
        raise Refusal("'{}' is measured on the bare board".format(args.setup))
    host = config["hosts"][setup["host"]]
    command, request = host_command(config, args.setup, None)
    print("image:   {}".format(host["image"]))
    print("command: {}".format(" ".join(command)))
    print("env:     {}".format(" ".join("{}={}".format(k, v) for k, v in sorted(host["environment"].items()))))
    print("request: {}".format(json.dumps(dict(request, prompt="<the question's token ids>"), sort_keys=True)))
    print("runtime: run --detach --pull never --name llm-hosts-<id> --runtime nvidia --network host "
          "--volume <models>:/models:ro")
    return 0


def cmd_setups(_args, config):
    for name, setup in config["setups"].items():
        lacks = []
        question = config["questions"][setup["question"]]
        if not question.get("reference"):
            lacks.append(question.get("missing", "no reference"))
        if not setup.get("serial"):
            if config["settings"][setup["setting"]].get("missing"):
                lacks.append(config["settings"][setup["setting"]]["missing"])
            files = config["models"][setup["model"]]["files"].values()
            if any(not (pinned.get("sha256") or pinned.get("git_blob")) for pinned in files):
                lacks.append("its model file has no pinned checksum yet")
        print("{:32} {}".format(name, "; ".join(lacks) or "ready"))
    return 0


# --------------------------------------------------------------------------
# serial: the bare board's log
# --------------------------------------------------------------------------


# The kernel's own lines, as arch/aarch64/src/llm.rs and gpu_answer.rs print
# them. One boot answers on the CPU alone and, with GPU support, once more
# with the matrix products on the GPU. Neither list of answer tokens holds
# the end token: the line with the end's reason tells whether the model chose it.
NOT_A_NEW_ANSWER = r"(?:(?!Prompt tokens: \[|End of the GPU's answer: ).)*?"
SERIAL_ANSWER = {
    "cpu": re.compile(
        r"Prompt tokens: \[(?P<prompt>[^\]]*)\]" + NOT_A_NEW_ANSWER
        + r"End of answer: (?P<end>[^\r\n]*)" + NOT_A_NEW_ANSWER
        + r"Answer tokens: \[(?P<tokens>[^\]]*)\]" + NOT_A_NEW_ANSWER
        + r"Prompt: (?P<prompt_n>\d+) tokens in (?P<prompt_ms>\d+) ms,(?P<prompt_said>[^\r\n]*)" + NOT_A_NEW_ANSWER
        + r"Answer: (?P<answer_n>\d+) tokens, (?P<steps>\d+) steps in (?P<answer_ms>\d+) ms,(?P<answer_said>[^\r\n]*)",
        re.S),
    "gpu": re.compile(
        r"End of the GPU's answer: (?P<end>[^\r\n]*)" + NOT_A_NEW_ANSWER
        + r"GPU answer tokens: \[(?P<tokens>[^\]]*)\]" + NOT_A_NEW_ANSWER
        + r"CPU for the rest: prompt (?P<prompt_n>\d+) tokens in (?P<prompt_ms>\d+) ms,(?P<prompt_said>[^;\r\n]*); "
        r"answer (?P<steps>\d+) steps in (?P<answer_ms>\d+) ms,(?P<answer_said>[^\r\n]*)", re.S),
}
SERIAL_ENDED_BY_THE_MODEL = {"cpu": "the model ended it", "gpu": "Stop"}
SERIAL_CLOCKS = re.compile(r"clocks: GPC 0 (\d+) Hz, GPUSYS \d+ Hz, memory (\d+) Hz")
SERIAL_GPU_UNITS = re.compile(r"gpcs \d+, tpcs (\d+) in GPC 0")
SERIAL_CORES = re.compile(r"tokens/s, on (\d+) core")
SERIAL_RATE = re.compile(r" (\d+\.\d\d) tokens/s(?:, on \d+ cores?)?")
SERIAL_GPU_STEP_ENDS = re.compile(r"GPU step \d+ of \d+ (done|FAILED)[^\r\n]*")
SERIAL_NEXT_BOOT = re.compile(r"SmallAIOS \S+ ready|Prompt tokens: \[")


def rate_fits(said, count, ms):
    """Whether a rate that the kernel printed fits the count and the time beside it.

    The kernel prints whole milliseconds, cut off, and a rate rounded to
    hundredths from its finer counter (onnx-rt/src/llm/report.rs). So the
    rate lies between the count over one millisecond more and the count over
    the time printed, give or take its rounding.
    """
    if not count or count <= 0 or not ms or ms <= 0:
        return False
    return count * 1000 / (ms + 1) - 0.005 - 1e-9 <= said <= count * 1000 / ms + 0.005 + 1e-9


def printed_rate(said, count, ms):
    """The rate in what the kernel printed after a time, or None if it is none that fits."""
    found = SERIAL_RATE.fullmatch(said.rstrip())
    if not found or not rate_fits(float(found.group(1)), count, ms):
        return None
    return float(found.group(1))


def ids_in(text):
    """The token ids of a list as the kernel prints it. None if it is not such a list."""
    if not re.fullmatch(r"\s*(?:\d+\s*(?:,\s*\d+\s*)*)?", text):
        return None
    return [int(word) for word in re.findall(r"\d+", text)]


def read_serial(text, config, question, which, setup):
    """One run from one boot's serial log: the CPU's answer, or the one with the GPU."""
    device = setup["device"]
    found = list(SERIAL_ANSWER[device].finditer(text))
    run = {"counted": True, "status": "failed", "reason": "", "client": {"missing": NO_NETWORK}}
    if not found:
        why = re.search(r"(No answer: [^\r\n]*|Answer ended early: [^\r\n]*|No model, no answer)", text)
        run["reason"] = "the log has no complete answer {}".format(
            "of the CPU alone" if device == "cpu" else "with the GPU") + (
                ": " + why.group(1).strip()[:200] if why else "")
        return run
    if which is None and len(found) > 1:
        raise Refusal("the log has {} answers; say which with --answer".format(len(found)))
    at = (which or 1) - 1
    if not 0 <= at < len(found):
        raise Refusal("the log has {} answers, not {}".format(len(found), at + 1))
    block = found[at]
    if device == "cpu":
        prompt = ids_in(block["prompt"])
    else:
        # The kernel keeps the prompt of the CPU's answer for the GPU's and
        # prints it once, so it is the last list before this answer.
        lists = re.findall(r"Prompt tokens: \[([^\]]*)\]", text[:block.start()])
        prompt = ids_in(lists[-1]) if lists else None
    tokens = ids_in(block["tokens"])
    if prompt is None or tokens is None:
        run["reason"] = "a list of tokens in the log cannot be read"
        return run
    run["end_token"] = "none"
    if tokens and tokens[-1] == question["end_token"]:
        run["end_token"] = "sent"
    elif block["end"].strip() == SERIAL_ENDED_BY_THE_MODEL[device]:
        # The model chose the end token, and the kernel counts it and its step.
        tokens.append(question["end_token"])
        run["end_token"] = "implied by the end's reason: " + block["end"].strip()
    prompt_n, prompt_ms, steps, answer_ms = (int(block[key]) for key in ("prompt_n", "prompt_ms", "steps", "answer_ms"))
    answer_n = int(block["answer_n"]) if device == "cpu" else len(tokens)
    run["tokens"] = tokens
    if prompt != question["prompt_ids"]:
        run["reason"] = "the log answers another prompt than question '{}'".format(question["name"])
        return run
    if prompt_n != len(prompt) or answer_n != len(tokens) or steps != len(tokens) - 1:
        run["reason"] = "the log's counts do not fit its tokens"
        return run
    printed = [printed_rate(block["prompt_said"], prompt_n, prompt_ms),
               printed_rate(block["answer_said"], steps, answer_ms)]
    if None in printed:
        # A serial line can lose a character on its way. A time that lost a
        # digit would give a rate many times too high.
        run["reason"] = "a rate in the log does not fit the count and the time beside it: the log is damaged"
        return run
    run["engine"] = timing("serial report of the bare board", prompt_n, prompt_ms, answer_n, steps, answer_ms)
    run["engine"].update(prompt_rate_printed=printed[0], answer_rate_printed=printed[1],
                         times="whole milliseconds, cut off; the printed rates are from the kernel's finer counter")
    run["status"], run["first_difference"], run["reason"] = judge(tokens, question)
    if device == "gpu" and run["status"] != "failed":
        # The kernel goes on with the GPU after the timed answer. If that
        # fails it switches the board off: such a boot gives no speed.
        rest = text[block.end():]
        next_boot = SERIAL_NEXT_BOOT.search(rest)
        ends = SERIAL_GPU_STEP_ENDS.search(rest[:next_boot.start()] if next_boot else rest)
        if ends is None:
            run["status"], run["reason"] = "failed", "the log ends before the kernel says that its GPU step is done"
        elif ends.group(1) != "done":
            run["status"], run["reason"] = "failed", "after the answer the kernel says: " + ends.group(0).strip()[:200]
    seen = {}
    for key, pattern in config["serial"]["rates"].items():
        found = sorted({float(value) for value in re.findall(pattern, text)})
        seen[key] = found or NOT_MEASURED
    if device == "gpu":
        # The kernel looks at the clocks between its steps: the last look
        # before this answer and the first after it. Both are kept.
        looks = [SERIAL_CLOCKS.findall(text[:block.start()])[-1:], SERIAL_CLOCKS.findall(text[block.end():])[:1]]
        looks = [look[0] for look in looks if look]
        for key, column in (("gpu_mhz", 0), ("memory_mhz", 1)):
            if seen[key] == NOT_MEASURED and looks:
                seen[key] = sorted({int(look[column]) / 1e6 for look in looks})
        seen["clock_looks"] = len(looks)
    heat = re.search(r"Highest temperature: (-?\d+(?:\.\d+)?) C", text[block.end():])
    seen["temperature_c_max"] = float(heat.group(1)) if heat else NOT_MEASURED
    seen["throttle"] = NOT_MEASURED
    units = SERIAL_GPU_UNITS.findall(text[:block.start()])
    cores = SERIAL_CORES.search(block.group(0))
    seen["gpu_units"] = int(units[-1]) if device == "gpu" and units else "not used" if device == "cpu" else NOT_MEASURED
    seen["cpu_cores"] = int(cores.group(1)) if cores else setup.get("cores", NOT_MEASURED)
    if not cores and setup.get("cores"):
        seen["cpu_cores_from"] = "the setup's entry in the config: the log does not print the cores of this answer"
    run["seen"] = seen
    return run


def cmd_serial(args, config):
    setup = setup_of(config, args.setup)
    if not setup.get("serial"):
        raise Refusal("'{}' is a setup for Linux: use `run`".format(args.setup))
    question = load_question(config, setup["question"])
    model = config["models"][setup["model"]]
    runs = []
    for path in args.logs:
        try:
            with open(path, "rb") as handle:
                raw = handle.read()
        except OSError:
            raise Refusal("a log cannot be read: {}".format(os.path.basename(path))) from None
        run = read_serial(raw.decode("utf-8", "replace"), config, question, args.answer, setup)
        # The log itself may name the machine and need not be in the repository.
        run["log_sha256"] = hashlib.sha256(raw).hexdigest()
        runs.append(run)
    bad = [run for run in runs if run["status"] == "failed"]
    result = {
        "format": FORMAT, "setup": args.setup, "simulated": False, "date": today(),
        "system": setup["system"], "version": args.version or "not given",
        "path": setup["path"],
        "model": {"name": model["name"], "dtype": setup["dtype"], "source": model["source"],
                  "files": model["files"], "note": "as pinned; a serial log does not show the file's checksum"},
        "question": dict({key: question[key] for key in ("name", "max_new_tokens", "rule", "mark", "reference_sha256")},
                         prompt_tokens=len(question["prompt_ids"])),
        "setting": {"name": "bare", "about": "bare board, the rates it finds", "mark": ""},
        "status": "failed" if bad else "ok", "reason": bad[0]["reason"] if bad else "",
        "runs": runs,
    }
    written = write_result(args.out, args.setup + ".json", result)
    print("{}: {} boots, {}{}".format(args.setup, len(runs), result["status"],
                                      result["reason"] and ", " + result["reason"]))
    print("result: {}".format(os.path.relpath(written)))
    return 0 if not bad else 2


# --------------------------------------------------------------------------
# tables
# --------------------------------------------------------------------------


def spread(values):
    """Median with lowest and highest, as text."""
    if not values:
        return None
    if len(values) == 1:
        return "{:.2f}".format(values[0])
    return "{:.2f} ({:.2f} to {:.2f})".format(statistics.median(values), min(values), max(values))


def table_row(result):
    """One table row from one result, or None if its speed may be in no table."""
    counted = [run for run in result["runs"] if run.get("counted")]
    if result["status"] != "ok" or not counted:
        return None
    good = [run for run in counted if run["status"] in ("ok", "differs by rounding")]
    if not good:
        return None
    bare = result["system"] == "SmallAIOS"
    marks = []

    def cells(kind):
        """Prompt and answer rate of all good runs, or why there are none."""
        timed = [run.get(kind) or {"missing": "not recorded"} for run in good]
        why = next((t["missing"] for t in timed if "missing" in t), None)
        if why is not None:
            return [why if why.startswith("none") else "none: " + why] * 2, []
        # From counts and milliseconds once more: the rates in the file are
        # rounded to three places, and rounding those again can be off by 0.01.
        # The bare board's milliseconds are cut off, so its kernel's own rate
        # is the more exact one; it is shown if it fits counts and time.
        rates = []
        for counts, time, printed in (("prompt_tokens", "prompt_ms", "prompt_rate_printed"),
                                      ("answer_steps", "answer_ms", "answer_rate_printed")):
            values = []
            for t in timed:
                count, ms = t[counts], t[time]
                if not count or not ms or ms <= 0:
                    continue
                if printed in t and not rate_fits(t[printed], count, ms):
                    raise Refusal("no tables are made:\n  - {}: a printed rate does not fit its count and time".format(
                        result["setup"]))
                values.append(t[printed] if printed in t else count * 1000 / ms)
            rates.append(values)
        return [spread(values) or NOT_MEASURED for values in rates], timed

    engine, engine_times = cells("engine")
    client, _ = cells("client")
    if not engine_times and not bare:
        # Only client times: they hold the host's server as well.
        client = [cell if cell.startswith("none") or cell == NOT_MEASURED else "at least " + cell for cell in client]
    need = BOOTS_MIN if bare else RUNS_COUNTED_MIN
    if len(good) == 1:
        marks.append("single run")
    elif len(good) < need:
        marks.append("fewer than {} {}".format(need, "boots" if bare else "runs"))
    left = [run for run in counted if run not in good]
    if left:
        marks.append("{} left out: {}".format(len(left), left[0]["reason"]))
    rounded = next((run for run in good if run["status"] == "differs by rounding"), None)
    if rounded:
        marks.append("differs by rounding at token {}".format(rounded["first_difference"]))
    same = [run["first_difference"] for run in good if result["question"]["rule"] == "position"
            and run.get("first_difference") is not None]
    if same:
        marks.append("same as the reference for {} tokens".format(min(same)))
    if result["question"].get("mark"):
        marks.append(result["question"]["mark"])
    differences = (result.get("board") or {}).get("setting_differences")
    if differences:
        marks.append("the board was not as setting {} says: {}".format(
            result["setting"]["name"], ", ".join(differences)))

    def clock(key):
        found = set()
        for run in good:
            value = run.get("seen", {}).get(key, NOT_MEASURED)
            if value == NOT_MEASURED:
                return NOT_MEASURED
            found.update(value)
        return sorted(found)

    clocks = {key: clock(key) for key in ("gpu_mhz", "memory_mhz", "cpu_mhz")}
    if bare:
        units = ["/".join(sorted({str(run.get("seen", {}).get(key, NOT_MEASURED)) for run in good}))
                 for key in ("cpu_cores", "gpu_units")]
    else:
        board = result.get("board") or {}
        online, in_use = (board.get("cpu") or {}).get("online"), (board.get("gpu") or {}).get("units_in_use")
        units = [NOT_MEASURED if online is None else "{} online".format(online),
                 "not used" if result["path"].startswith("CPU") else NOT_MEASURED if in_use is None else str(in_use)]
    version = result.get("version") or "not given"
    return {
        "result": result, "cells": [result["system"] + ("" if version == "not given" else " " + version), result["path"],
                                    engine[0], engine[1], client[0], client[1], str(len(good)),
                                    " / ".join(units),
                                    " / ".join(c if c == NOT_MEASURED else ", ".join("{:g}".format(v) for v in c)
                                               for c in clocks.values()),
                                    "; ".join(marks)],
        "clocks": clocks,
    }


def equal_clocks(rows):
    """Whether hosts and SmallAIOS ran within 5 % of each other, and what differs if not."""
    bare = [row for row in rows if row["result"]["system"] == "SmallAIOS"]
    hosts = [row for row in rows if row["result"]["system"] != "SmallAIOS"]
    if not bare or not hosts:
        return False, ["no result of {} to compare with".format("a host" if bare else "SmallAIOS")]
    differences = []
    for key, name in (("gpu_mhz", "GPU"), ("memory_mhz", "memory"), ("cpu_mhz", "CPU")):
        for side, members in (("the bare board", bare), ("Linux", hosts)):
            without = [row["result"].get("path") for row in members if row["clocks"][key] == NOT_MEASURED]
            if without:
                paths = "; ".join(path for path in without if path)
                differences.append("{} rate not measured on {}{}".format(name, side, paths and " ({})".format(paths)))
        all_ours = [value for row in bare if row["clocks"][key] != NOT_MEASURED for value in row["clocks"][key]]
        all_theirs = [value for row in hosts if row["clocks"][key] != NOT_MEASURED for value in row["clocks"][key]]
        if not all_ours or not all_theirs:
            continue
        low, high = min(all_ours + all_theirs), max(all_ours + all_theirs)
        if low <= 0 or high / low - 1 > EQUAL_CLOCKS:
            differences.append("{}: SmallAIOS {} MHz, Linux {} MHz".format(name, *(
                "{:g}".format(min(side)) if min(side) == max(side) else "{:g} to {:g}".format(min(side), max(side))
                for side in (all_ours, all_theirs))))
    return not differences, differences


def cmd_tables(args, _config):
    results, refused = [], []
    for path in sorted(glob.glob(os.path.join(args.directory, "*.json"))):
        with open(path, encoding="utf-8") as handle:
            text = handle.read()
        name = os.path.basename(path)
        found = private_parts(text)
        if found:
            refused.append("{}: holds {}".format(name, ", ".join(found)))
            continue
        result = json.loads(text)
        if result.get("format") != FORMAT or "runs" not in result:
            refused.append("{}: not a result of format {}".format(name, FORMAT))
        elif result.get("simulated") and not args.simulated:
            refused.append("{}: made with made-up system files".format(name))
        else:
            results.append(result)
    if refused:
        raise Refusal("no tables are made:\n  - " + "\n  - ".join(refused))

    rows = {id(result): table_row(result) for result in results}
    bare = [r for r in results if r["system"] == "SmallAIOS"]
    hosts = [r for r in results if r["system"] != "SmallAIOS"]
    keys = sorted({(r["question"]["name"] != "recorded", r["question"]["name"], r["setting"]["name"],
                    r["model"]["dtype"] != "BF16", r["model"]["dtype"]) for r in hosts})
    covered = {(key[1], key[4]) for key in keys}
    keys = sorted(set(keys) | {(r["question"]["name"] != "recorded", r["question"]["name"], "bare",
                               r["model"]["dtype"] != "BF16", r["model"]["dtype"]) for r in bare
                              if (r["question"]["name"], r["model"]["dtype"]) not in covered})
    lines = []
    if args.simulated:
        lines += ["**SIMULATED: made with made-up system files. Not a measurement.**", ""]
    for _, question, setting, _, dtype in keys:
        members = [r for r in bare if r["question"]["name"] == question and r["model"]["dtype"] == dtype]
        members += [r for r in hosts if (r["question"]["name"], r["setting"]["name"], r["model"]["dtype"])
                    == (question, setting, dtype)]
        shown = [rows[id(r)] for r in members if rows[id(r)]]
        if not shown:
            continue
        about = next((r["setting"]["about"] for r in members if r["setting"]["name"] == setting), "bare board")
        equal, differences = equal_clocks(shown)
        lines.append("### {} question, {}, {}".format(question.capitalize(), dtype, about))
        lines.append("")
        if setting == "bare":
            pass
        elif equal:
            lines.append("At equal clocks: the GPU, memory and CPU rates of both sides lie within 5 % of each other.")
        elif setting == "B":
            lines.append("Near SmallAIOS's clocks, not at equal clocks: {}. No conclusion about the software "
                         "alone.".format("; ".join(differences)))
        else:
            lines.append("Not at equal clocks: {}.".format("; ".join(differences)))
        mark = next((r["setting"]["mark"] for r in members if r["setting"]["name"] == setting), "")
        if mark and mark != "not at equal clocks":
            lines.append(mark[0].upper() + mark[1:] + ".")
            if any((r.get("board") or {}).get("setting_differences") for r in members if rows[id(r)]):
                lines.append("That did not hold for every row: see the marks.")
        if any(r["question"].get("mark", "").startswith("provisional") for r in members):
            lines.append("Any factor from this table is provisional: it rests on the 7 answer steps of the "
                         "recorded question.")
        lines += ["", "Rates in tokens/s: median (lowest to highest). Engine times are taken inside the engine, "
                  "client times by the script over HTTP. The bare board's rates are the ones its kernel printed, "
                  "checked against its counts and times. Runs: counted requests under Linux, boots on the bare "
                  "board. Clocks: every rate seen at a look during the runs.", "",
                  "| System | Path | Engine: prompt | Engine: answer | Client: prompt | Client: answer | Runs "
                  "| CPU cores / GPU units in use | GPU / memory / CPU, MHz | Marks |",
                  "|---|---|---|---|---|---|---|---|---|---|"]
        lines += ["| " + " | ".join(row["cells"]) + " |" for row in shown]
        lines.append("")
    out = [r for r in results if not rows[id(r)]]
    if out:
        lines += ["### In no speed table", ""]
        for result in out:
            first = next((run for run in result["runs"] if run.get("counted") and run["status"] != "ok"), {})
            where = first.get("first_difference")
            lines.append("- `{}` ({}, {}): {}, {}{}".format(
                result["setup"], result["system"], result["path"], result["status"],
                result["reason"] or first.get("reason", "no counted run"),
                "" if where is None else "; first difference at token {}".format(where)))
        lines.append("")
    print("\n".join(lines).rstrip())
    return 0


# --------------------------------------------------------------------------


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--config", default=str(CONFIG), help="pins, options and setups (default: %(default)s)")
    commands = parser.add_subparsers(dest="command", required=True)

    def common(sub, models=True):
        sub.add_argument("--out", default=str(OUT), help="result directory; the only place written to")
        if models:
            sub.add_argument("--models", help="directory with the model files; given to the host read-only")
            sub.add_argument("--logger", help="file that `sudo tegrastats --interval 1000 --logfile FILE` writes")

    sub = commands.add_parser("setups", help="list the setups")
    sub = commands.add_parser("check", help="look at the board; change nothing")
    sub.add_argument("setup", nargs="?")
    sub.add_argument("--record", action="store_true",
                     help="also keep the report and the system files as read, in the result directory")
    common(sub)
    sub = commands.add_parser("plan", help="print what `run` would start")
    sub.add_argument("setup")
    sub = commands.add_parser("run", help="check, start the host, measure, stop it")
    sub.add_argument("setup")
    sub.add_argument("--runs", type=int, default=RUNS_COUNTED_MIN, help="counted runs, at least 5")
    common(sub)
    sub = commands.add_parser("serial", help="result file from serial logs of the bare board, one log per boot")
    sub.add_argument("setup")
    sub.add_argument("logs", nargs="+")
    sub.add_argument("--answer", type=int, help="which answer of each log, from 1, if a log has several")
    sub.add_argument("--version", help="the commit that was booted")
    common(sub, models=False)
    sub = commands.add_parser("tables", help="tables of the result page")
    sub.add_argument("directory", nargs="?", default=str(OUT))
    sub.add_argument("--simulated", action="store_true", help=argparse.SUPPRESS)

    args = parser.parse_args(argv)
    try:
        config = load_config(args.config)
        global PUBLIC_WORDS  # pylint: disable=global-statement
        PUBLIC_WORDS = pathlib.Path(__file__).read_text(encoding="utf-8") + json.dumps(config)
        return {"setups": cmd_setups, "check": cmd_check, "plan": cmd_plan, "run": cmd_run,
                "serial": cmd_serial, "tables": cmd_tables}[args.command](args, config)
    except Refusal as error:
        print("refused: {}".format(error), file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
