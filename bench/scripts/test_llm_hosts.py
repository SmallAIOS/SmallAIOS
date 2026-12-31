#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Tests for llm_hosts.py: no board, no GPU and no container are needed.

The script runs against a directory of made-up system files and a made-up
container runtime that starts a made-up host (llm_hosts_fakes/). Most tests
build their system files here from the formats that L4T 36 documents.
RecordedBoardTests runs `check` on the files that `check --record` kept on
the board on 2026-12-31 (task 2.4 of llm-host-comparison-v1), and
`serial` reads the bare board's log of the same day, cut to the kernel's
report lines.

    python3 bench/scripts/test_llm_hosts.py
"""

import contextlib
import hashlib
import importlib.util
import io
import json
import os
import pathlib
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
import unittest

sys.dont_write_bytecode = True
HERE = pathlib.Path(__file__).resolve().parent
SCRIPT = HERE / "llm_hosts.py"
REPO = HERE.parents[1]
REFERENCE = json.loads((REPO / "onnx-rt/tests/fixtures/granite-4.0-350m/reference.json").read_text())
ANSWER = REFERENCE["generated_ids"]
END = 100257
# Made up, and put together here so that no check of the repository finds them.
SOMEBODYS_HOME = "/" + "home/somebody"
SOMEBODYS_MAIL = "somebody" + "@" + "example.org"

spec = importlib.util.spec_from_file_location("llm_hosts", SCRIPT)
llm_hosts = importlib.util.module_from_spec(spec)
spec.loader.exec_module(llm_hosts)

MODES = ["MAXN", "10W", "15W", "25W", "40W", "MAXN_SUPER", "30W"]
LOGGER_LINE = ("12-31-2026 20:00:01 RAM 2345/15656MB (lfb 3x4MB) SWAP 0/7828MB (cached 0MB) "
               "CPU [1%@1190,0%@1190,0%@1190,0%@1190,off,off,off,off] EMC_FREQ 0%@2133 GR3D_FREQ 0%@[305] "
               "cpu@41C tj@41.5C VDD_IN 6105mW/6105mW VDD_CPU_GPU_CV 615mW/615mW VDD_SOC 1464mW/1464mW\n")

# Made up, in the form of the bare board's log of 2026-12-31: the CPU's answer,
# then the one with the matrix products on the GPU. The kernel prints neither
# list with the end token. BARE_LOG below is the recording itself.
SERIAL_LOG = """\
[llm]  Tokenizer read in 412 ms, model in 9731 ms
[llm]  Heap in use after loading: 67 MiB
[llm]  Prompt: What is the capital of France?
[llm]  Prompt tokens: {prompt}
[tick] heartbeat 3 ticks=3004 irqs=2993 uptime_ms=3005 temp_c=32.5 fan=full work=accepted
[llm] | The
[llm] >  capital of France is Paris.
[llm]  End of answer: the model ended it
[llm] | The capital of France is Paris.
[llm]  Answer tokens: {answer}
[llm]  Prompt: 37 tokens in 2986 ms, 12.39 tokens/s
[llm]  Answer: 8 tokens, 7 steps in 1143 ms, 6.12 tokens/s, on 1 core
[llm]  Longest time between two checks: 912 ms while loading, 164 ms while answering
[llm]  Most memory used: 67 MiB of heap, 11 KiB of 512 KiB of stack
[llm]  Highest temperature: 32.8 C
"""
SERIAL_LOG_GPU = """\
[gpu]  gpcs 1, tpcs 4 in GPC 0 (register 0x440004)
[gpu]  clocks: GPC 0 306000000 Hz, GPUSYS 918000000 Hz, memory 2133000000 Hz
[gpu]  clocks: GPC 0 306000000 Hz, GPUSYS 918000000 Hz, memory 204000000 Hz
[llm] | The capital of
[llm]  End of the GPU's answer: Stop
[llm] | The capital of France is Paris.
[llm]  GPU answer tokens: {answer}
[llm]  GPU for all matrix products, CPU for the rest: prompt 37 tokens in 3500 ms, 10.57 tokens/s; \
answer 7 steps in 851 ms, 8.22 tokens/s
[llm]  CPU alone, before: prompt 12.39 tokens/s, answer 6.12 tokens/s
[gpu]  clocks: GPC 0 306000000 Hz, GPUSYS 918000000 Hz, memory 665600000 Hz
[gpu]  clocks: GPC 0 306000000 Hz, GPUSYS 918000000 Hz, memory 2133000000 Hz
[llm]  Highest temperature: 35.4 C
[gpu]  GPU step 10 of 10 done
"""
BARE_LOG = REPO / "docs/benchmarks/data/llm-hosts-orin-nx/bare-board/2026-12-31-gpu-step10-run2.cut.log"


def free_port():
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


def tree(root):
    """Every file below root with its content's checksum."""
    found = {}
    for folder, _, names in os.walk(root):
        for name in names:
            path = pathlib.Path(folder) / name
            found[str(path.relative_to(root))] = hashlib.sha256(path.read_bytes()).hexdigest()
    return found


class Sandbox(unittest.TestCase):
    """A made-up board in a temporary directory."""

    setup = "llama-gpu-0-recorded"
    user = "tester42"

    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="llm-hosts-test-")
        self.addCleanup(temporary.cleanup)
        self.box = pathlib.Path(temporary.name)
        self.root = self.box / "board"
        self.state = self.box / "runtime"
        self.out = self.box / "out"
        self.models = self.box / "models"
        self.logger = self.box / "tegrastats.log"
        for folder in (self.state, self.models, self.box / "home", self.box / "tmp", self.box / "cwd"):
            folder.mkdir()
        self.addCleanup(self.end_containers)
        self.board("15W")
        self.config = json.loads((REPO / "bench/configs/llm-hosts.json").read_text())
        self.config["limits"].update(start_timeout_seconds=3, request_timeout_seconds=5)
        images = {}
        for host in self.config["hosts"].values():
            host["port"] = free_port()
            images[host["image"]] = {"RepoDigests": [host["image"]], "Size": 15_000_000_000}
        self.images(images)
        for model in self.config["models"].values():
            for relative, pinned in model["files"].items():
                if pinned.get("bytes"):
                    self.model_file(relative, pinned, b"weights of " + relative.encode())
        self.scenario(tokens=ANSWER[:-1])
        self.save_config()

    # -- building the made-up board ------------------------------------

    def put(self, path, text, root=None):
        target = (root or self.root) / path.lstrip("/")
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(str(text))
        return target

    def board(self, mode, tool=True, status=True):
        self.put("/etc/nv_tegra_release", "# R36 (release), REVISION: 4.7, GCID: 42132812, BOARD: generic, "
                 "EABI: aarch64, DATE: Thu Sep 18 22:54:44 UTC 2025\n# KERNEL_VARIANT: oot\n")
        self.put("/etc/nvpmodel.conf", "".join(
            "< POWER_MODEL ID={} NAME={} >\nCPU_ONLINE CORE_0 1\nGPU MAX_FREQ -1\n\n".format(number, name)
            for number, name in enumerate(MODES)) + "< PM_CONFIG DEFAULT=2 >\n")
        self.mode(mode, tool, status)
        self.put("/sys/class/hwmon/hwmon1/in1_label", "VDD_IN\n")
        self.put("/sys/class/hwmon/hwmon1/in1_input", "5088\n")
        self.put("/sys/class/hwmon/hwmon1/curr1_input", "1200\n")
        self.put("/sys/class/hwmon/hwmon1/in2_label", "VDD_CPU_GPU_CV\n")
        self.put("/sys/class/hwmon/hwmon1/in2_input", "4960\n")
        self.put("/sys/class/hwmon/hwmon1/curr2_input", "9999\n")
        self.put("/sys/class/hwmon/hwmon2/oc1_event_cnt", "0\n")
        for number, (kind, value) in enumerate(
                [("cpu-thermal", 41000), ("gpu-thermal", 40000), ("tj-thermal", 41500), ("cv0-thermal", -256000)]):
            self.put("/sys/class/thermal/thermal_zone{}/type".format(number), kind + "\n")
            self.put("/sys/class/thermal/thermal_zone{}/temp".format(number), "{}\n".format(value))
        for number, (kind, value) in enumerate([("pwm-fan", 2), ("cpu-hot", 0)]):
            self.put("/sys/class/thermal/cooling_device{}/type".format(number), kind + "\n")
            self.put("/sys/class/thermal/cooling_device{}/cur_state".format(number), "{}\n".format(value))
        self.put("/sys/class/devfreq/17000000.gpu/cur_freq", "306000000\n")
        self.put("/sys/class/devfreq/17000000.gpu/max_freq", "612000000\n")
        self.put("/sys/class/devfreq/17000000.gpu/min_freq", "153600000\n")
        self.put("/sys/devices/platform/gpu.0/load", "0\n")
        self.put("/sys/devices/platform/gpu.0/tpc_pg_mask", "12\n")
        self.put("/sys/devices/system/cpu/online", "0-3\n")
        for core in range(4):
            self.put("/sys/devices/system/cpu/cpu{}/cpufreq/scaling_cur_freq".format(core), "1190400\n")
            self.put("/sys/devices/system/cpu/cpu{}/cpufreq/scaling_max_freq".format(core), "1497600\n")
        self.put("/proc/meminfo", "MemTotal:       15656000 kB\nMemAvailable:   13100000 kB\n")
        self.put("/test/disk_free_bytes", 60_000_000_000)

    def mode(self, name, tool=True, status=True):
        """Puts the board into a power mode, as its files and its tool would tell."""
        status_file = self.root / "var/lib/nvpmodel/status"
        tool_file = self.root / "usr/sbin/nvpmodel"
        for path in (status_file, tool_file):
            path.unlink(missing_ok=True)
        if status:
            self.put("/var/lib/nvpmodel/status", "pmode:{:04d}\n".format(MODES.index(name)))
        if tool:
            tool = name if tool is True else tool
            self.put("/usr/sbin/nvpmodel", "#!/bin/sh\n[ \"$*\" = -q ] || exit 9\n"
                     "echo 'NV Power Mode: {}'\necho {}\n".format(tool, MODES.index(tool)))
            tool_file.chmod(0o755)

    def images(self, images):
        (self.state / "images.json").write_text(json.dumps(images))

    def model_file(self, relative, pinned, content):
        path = self.models / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content)
        pinned["bytes"] = len(content)
        if "sha256" in pinned:
            pinned["sha256"] = hashlib.sha256(content).hexdigest()
        else:
            pinned["git_blob"] = hashlib.sha1(b"blob %d\0" % len(content) + content).hexdigest()

    def scenario(self, **scenario):
        (self.state / "scenario.json").write_text(json.dumps(scenario))

    def settings(self, **settings):
        (self.state / "settings.json").write_text(json.dumps(settings))

    def save_config(self):
        (self.box / "config.json").write_text(json.dumps(self.config))

    def reference(self, **more):
        """A reference file of our own for the recorded question."""
        path = self.box / "reference.json"
        path.write_text(json.dumps(dict(REFERENCE, **more)))
        self.config["questions"]["recorded"]["reference"] = str(path)
        self.save_config()

    def fresh_logger(self):
        self.logger.write_text(LOGGER_LINE)

    # -- running the script --------------------------------------------

    def environment(self, runtime=True):
        env = {
            "PATH": os.environ["PATH"], "HOME": str(self.box / "home"), "TMPDIR": str(self.box / "tmp"),
            "LOGNAME": self.user, "PYTHONDONTWRITEBYTECODE": "1",
            "LLM_HOSTS_TEST_ROOT": str(self.root), "LLM_HOSTS_TEST_INTERVAL": "0.05",
            "FAKE_RUNTIME_DIR": str(self.state),
        }
        if runtime:
            env["LLM_HOSTS_TEST_RUNTIME"] = str(HERE / "llm_hosts_fakes/runtime.py")
        return env

    def command(self, *words):
        return [sys.executable, str(SCRIPT), "--config", str(self.box / "config.json"), *words]

    def script(self, *words, runtime=True):
        return subprocess.run(self.command(*words), capture_output=True, text=True, check=False,
                              env=self.environment(runtime), cwd=self.box / "cwd", timeout=120)

    def paths(self):
        return ["--out", str(self.out), "--models", str(self.models), "--logger", str(self.logger)]

    def check(self, *words, **more):
        return self.script("check", *words, *self.paths(), **more)

    def run_setup(self, setup=None, code=None):
        done = self.script("run", setup or self.setup, *self.paths())
        if code is not None:
            self.assertEqual(done.returncode, code, done.stdout + done.stderr)
        return done

    def result(self, setup=None):
        return json.loads((self.out / ((setup or self.setup) + ".json")).read_text())

    def calls(self):
        try:
            return [json.loads(line) for line in (self.state / "calls.jsonl").read_text().splitlines()]
        except OSError:
            return []

    def requests(self):
        return [json.loads(line) for line in (self.state / "requests.jsonl").read_text().splitlines()]

    def started(self):
        return [call for call in self.calls() if call[0] == "run"]

    def end_containers(self):
        for path in (self.state / "containers").glob("*") if (self.state / "containers").is_dir() else []:
            if path.suffix != ".log":
                with contextlib.suppress(OSError, ValueError):
                    os.kill(int(path.read_text()), signal.SIGKILL)

    def assert_refused(self, done, *words):
        self.assertEqual(done.returncode, 1, done.stdout + done.stderr)
        for word in words:
            self.assertIn(word, done.stdout + done.stderr)

    def assert_no_host(self, *words):
        """`check` says no, and `run` starts nothing and writes no result."""
        self.assert_refused(self.check(self.setup), "No host would be started", *words)
        self.assert_refused(self.run_setup(), "no host is started", *words)
        self.assertEqual(self.started(), [])
        self.assertFalse((self.out / (self.setup + ".json")).exists())

    def assert_host_allowed(self):
        done = self.check(self.setup)
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        self.assertIn("A host may start for " + self.setup, done.stdout)
        return done


class CheckTests(Sandbox):
    """Task 1.2."""

    def test_report_names_what_the_first_visit_needs(self):
        self.fresh_logger()
        done = self.check()
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        for word in ("l4t: 36.4.7", "power_mode: 15W", "MAXN', '10W', '15W', '25W', '40W", "input_millivolt: 5088",
                     "input_milliamp: 1200", "memory_mhz: 2133", "disk_free_gb: 60.0", "version: 27.5.1",
                     "nvidia: True", "units_in_use: 2", "hz_max: 612000000", "online: 4", "tj-thermal: 41.5"):
            self.assertIn(word, done.stdout)
        self.assertNotIn("cv0-thermal", done.stdout, "a zone that is off has no temperature")

    def test_memory_rate_without_logger_is_not_measured(self):
        done = self.check()
        self.assertIn("memory_mhz: not measured", done.stdout)
        self.assertIn("the logger's file is missing", done.stdout)

    def test_modes_up_to_25_watts_may_start_a_host(self):
        for mode in ("10W", "15W", "25W"):
            with self.subTest(mode=mode):
                self.mode(mode)
                self.assert_host_allowed()

    def test_modes_above_25_watts_start_no_host(self):
        for mode, why in (("40W", "above 25 W"), ("MAXN", "no power budget"), ("MAXN_SUPER", "no power budget")):
            with self.subTest(mode=mode):
                self.mode(mode)
                self.assert_no_host("the board is in the {} mode".format(mode), why)

    def test_unknown_mode_starts_no_host(self):
        self.mode("30W")
        self.assert_no_host("the mode '30W', which is unknown here")

    def test_mode_that_cannot_be_read_starts_no_host(self):
        self.mode("15W", tool=False, status=False)
        self.assert_no_host("the power mode is unknown: it cannot be read")

    def test_mode_number_outside_the_list_starts_no_host(self):
        self.mode("15W", tool=False)
        self.put("/var/lib/nvpmodel/status", "pmode:0042\n")
        self.assert_no_host("mode 42 of an unknown list")

    def test_one_way_to_read_the_mode_is_enough(self):
        for tool, status in ((False, True), (True, False)):
            with self.subTest(tool=tool, status=status):
                self.mode("25W", tool=tool, status=status)
                self.assert_host_allowed()

    def test_two_ways_that_disagree_start_no_host(self):
        self.mode("15W", tool="MAXN")
        self.assert_no_host("two ways to read it disagree")
        self.mode("MAXN", tool="15W")
        self.assert_no_host("two ways to read it disagree")

    def test_tool_is_only_asked_to_report(self):
        # The made-up tool fails for anything but `-q`.
        self.mode("15W", status=False)
        self.assertIn("power_mode: 15W", self.check().stdout)

    def test_current_that_cannot_be_read_starts_no_host(self):
        for name in ("curr1_input", "in1_input", "in1_label"):
            with self.subTest(file=name):
                self.board("15W")
                (self.root / "sys/class/hwmon/hwmon1" / name).unlink()
                self.assert_no_host("input current or voltage (VDD_IN) cannot be read")
        self.board("15W")
        self.put("/sys/class/hwmon/hwmon1/curr1_input", "not a number\n")
        self.assert_no_host("cannot be read")
        self.board("15W")
        self.assert_host_allowed()

    def test_temperature_that_cannot_be_read_starts_no_host(self):
        shutil.rmtree(self.root / "sys/class/thermal")
        self.assert_no_host("the chip's temperature cannot be read")

    def test_limit_already_passed_starts_no_host(self):
        self.put("/sys/class/hwmon/hwmon1/curr1_input", "4801\n")
        self.assert_no_host("input current 4.80 A, above 4.8 A")
        self.put("/sys/class/hwmon/hwmon1/curr1_input", "4800\n")
        self.assert_host_allowed()
        self.put("/sys/class/thermal/thermal_zone1/temp", "85000\n")
        self.assert_no_host("chip at 85.0 C")
        self.put("/sys/class/thermal/thermal_zone1/temp", "84900\n")
        self.assert_host_allowed()

    def test_too_little_disk_starts_no_host(self):
        self.put("/test/disk_free_bytes", 1_900_000_000)
        self.assert_no_host("too little disk: 1.9 GB free, 2 GB are needed")
        self.put("/test/disk_free_bytes", 2_100_000_000)
        self.assert_host_allowed()

    def test_disk_for_the_download_is_asked_for_before_the_image_is_there(self):
        self.images({})
        self.put("/test/disk_free_bytes", 25_000_000_000)
        self.assert_no_host("too little disk: 25.0 GB free, 26 GB are needed before the image is fetched")
        self.put("/test/disk_free_bytes", 27_000_000_000)
        done = self.check(self.setup)
        self.assertNotIn("too little disk", done.stdout)
        self.assertIn("the image is not on the board", done.stdout)

    def test_missing_image_starts_no_host_and_fetches_nothing(self):
        self.images({})
        self.assert_no_host("the image is not on the board", "The script fetches nothing")
        self.assertEqual({call[0] for call in self.calls()}, {"version", "info", "image"})

    def test_other_image_under_the_same_name_starts_no_host(self):
        image = self.config["hosts"]["llama.cpp-b8708"]["image"]
        other = image.split("@")[0] + "@sha256:" + "0" * 64
        self.images({image: {"RepoDigests": [other], "Size": 1}})
        self.assert_no_host("the image on the board has another checksum than the pinned")

    def test_wrong_model_checksum_starts_no_host(self):
        name = "granite-4.0-350m-bf16.gguf"
        good = (self.models / name).read_bytes()
        (self.models / name).write_bytes(good[:-1] + b"X")
        self.assert_no_host("model file {} has another checksum than the pinned one".format(name))
        (self.models / name).write_bytes(good + b"X")
        self.assert_no_host("model file {} has {} bytes, pinned are {}".format(name, len(good) + 1, len(good)))
        (self.models / name).unlink()
        self.assert_no_host("model file {} is missing".format(name))
        (self.models / name).write_bytes(good)
        self.assert_host_allowed()

    def test_small_files_of_the_safetensors_directory_are_checked_too(self):
        self.setup = "vllm-gpu-A-recorded"
        self.mode("25W")
        done = self.check(self.setup)
        self.assertNotIn("model file", done.stdout)
        (self.models / "granite-4.0-350m/config.json").write_text("{}")
        self.assert_refused(self.check(self.setup), "model file granite-4.0-350m/config.json has")

    def test_model_without_a_pinned_checksum_starts_no_host(self):
        self.setup = "llama-cpu1-f16-A-recorded"
        self.mode("25W")
        (self.models / "granite-4.0-350m-f16.gguf").write_bytes(b"something")
        self.assert_no_host("model file granite-4.0-350m-f16.gguf has no pinned checksum yet")

    def test_missing_runtime_starts_no_host(self):
        done = self.check(self.setup, runtime=False)
        self.assert_refused(done, "no container runtime")
        self.settings(runtimes={"runc": {}})
        self.assert_no_host("the container runtime has no NVIDIA support")
        self.settings(version_error="permission denied while trying to connect to the Docker daemon socket")
        self.assert_no_host("this user may not start containers", "the script does not use sudo")

    def test_too_little_memory_starts_no_host(self):
        self.put("/proc/meminfo", "MemAvailable:   3000000 kB\n")
        self.assert_no_host("too little free memory: 2929 MB, 4096 MB are needed")

    def test_setting_a_needs_the_25_watt_mode_and_does_not_set_it(self):
        self.setup = "llama-gpu-A-recorded"
        self.assert_no_host("setting A needs the mode 25W, the board is in 15W", "The owner changes modes")
        self.mode("25W")
        done = self.assert_host_allowed()
        self.assertIn("gpu_units is 2, the setting expects 4", done.stdout)

    def test_setting_b_and_the_longer_question_are_not_ready(self):
        self.mode("25W")
        self.setup = "llama-gpu-B-recorded"
        self.assert_no_host("CPU and memory rates are not recorded yet", "needs the memory rate")
        self.setup = "llama-gpu-A-longer"
        self.assert_no_host("the longer question is not recorded yet")

    def test_setting_b_needs_a_fresh_logger(self):
        self.mode("25W")
        self.setup = "llama-gpu-B-recorded"
        del self.config["settings"]["B"]["missing"]
        self.save_config()
        self.assert_no_host("setting B needs the memory rate, which is not measured: the logger's file is missing")
        self.fresh_logger()
        os.utime(self.logger, (time.time() - 60, time.time() - 60))
        self.assert_no_host("the logger's file is old")
        self.logger.write_text(LOGGER_LINE.replace("EMC_FREQ 0%@2133 ", ""))
        self.assert_no_host("has no memory rate")
        self.fresh_logger()
        self.assert_host_allowed()

    def test_config_cannot_raise_a_limit(self):
        self.config["limits"].update(
            modes_allowed=["10W", "15W", "25W", "40W", "MAXN", "MAXN_SUPER"], modes_refused={},
            current_ma_max=9000, power_mw_max=60000, power_over_seconds=600, temperature_mc_max=110000)
        self.save_config()
        limit = llm_hosts.limits(self.config)
        self.assertEqual(limit["modes_allowed"], ["10W", "15W", "25W"])
        self.assertEqual([limit[key] for key in ("current_ma_max", "power_mw_max", "power_over_seconds",
                                                 "temperature_mc_max")], [4800, 25000, 5, 85000])
        for mode in ("40W", "MAXN", "MAXN_SUPER"):
            self.mode(mode)
            self.assert_no_host("a host starts only in 10W, 15W, 25W")
        self.mode("15W")
        self.put("/sys/class/hwmon/hwmon1/curr1_input", "4801\n")
        self.assert_no_host("above 4.8 A")

    def test_config_can_lower_a_limit(self):
        self.config["limits"].update(current_ma_max=1000, modes_allowed=["10W"])
        self.save_config()
        self.assert_no_host("input current 1.20 A, above 1.0 A", "a host starts only in 10W")

    def test_check_writes_nothing_at_all(self):
        self.fresh_logger()
        for mode, words, code in (("15W", (), 0), ("15W", (self.setup,), 0), ("MAXN", (self.setup,), 1)):
            self.mode(mode)
            before = tree(self.box)
            self.assertEqual(self.check(*words).returncode, code)
            after = tree(self.box)
            for log in ("runtime/calls.jsonl", "runtime/sessions.jsonl"):
                after.pop(log)
                before.pop(log, None)
            self.assertEqual(before, after)
        self.assertFalse(self.out.exists())
        self.assertEqual(tree(HERE).keys() - {"llm_hosts.py", "test_llm_hosts.py"},
                         {"llm_hosts_fakes/runtime.py", "llm_hosts_fakes/host.py"} | (tree(HERE).keys() & {
                             "baseline-docker.sh", "baseline-k8s.sh", "baseline-linux.sh", "Dockerfile.bench",
                             "download-models.sh", "gguf_compare.py", "test_gguf_compare.py"}),
                         "the script left a file beside itself")

    def test_record_keeps_what_was_read_in_the_result_directory_only(self):
        before = tree(self.box)
        done = self.check("--record")
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        after = tree(self.box)
        new = sorted(set(after) - set(before) - {"runtime/calls.jsonl", "runtime/sessions.jsonl"})
        self.assertTrue(new and all(path.startswith("out/check-") for path in new), new)
        self.assertEqual({k: v for k, v in after.items() if k in before}, before)
        kept = [path.split("/files/")[1] for path in new if "/files/" in path]
        self.assertIn("etc/nvpmodel.conf", kept)
        self.assertIn("sys/class/hwmon/hwmon1/curr1_input", kept)
        report = json.loads(next((self.out).glob("check-*/report.json")).read_text())
        self.assertEqual(report["report"]["power_mode"], "15W")

    def test_script_has_no_word_for_changing_the_board(self):
        source = SCRIPT.read_text()
        code = source.split('"""', 2)[2]
        # As a word of its own in quotes it would be part of a command.
        for word in (r"""["']sudo["']""", r"""["']-m["']""", "jetson_clocks", r"\bapt(-get)?\b", r"""["']pull["']""",
                     r"os\.system", "shell=True", r"""["']su["']""", "devfreq/.*(min|max)_freq.*\"w", "os.remove",
                     "os.unlink", "rmtree", "chmod", "chown"):
            self.assertIsNone(re.search(word, code), word)
        self.assertEqual(code.count('"w"'), 1, "one place writes files: result, host log and --record use it")
        self.assertEqual(len(re.findall(r"\bopen\(", code)), 6, "and every other file is opened to be read")
        self.assertEqual(len(re.findall(r"subprocess\.(run|Popen|call|check_\w+)\(", code)), 2,
                         "`nvpmodel -q` and the container runtime are the only programs run")

    def test_runtime_is_asked_for_nothing_else(self):
        runtime = llm_hosts.Runtime(llm_hosts.Board())
        runtime.program, runtime.own = "/bin/true", "llm-hosts-1-own"
        for words in (("pull", "x"), ("system", "prune"), ("exec", "x"), ("image", "rm", "x"), ("start", "x"),
                      ("kill", "another"), ("stop", "another"), ("rm", "--force", "another"),
                      ("logs", "another"), ("inspect", "another")):
            with self.subTest(words=words), self.assertRaises(AssertionError):
                runtime.call(*words)
        self.assertEqual(runtime.call("stop", "llm-hosts-1-own")[0], 0)
        runtime.own = None
        with self.assertRaises(AssertionError):
            runtime.call("kill", "anything")


RECORD = REPO / "docs/benchmarks/data/llm-hosts-orin-nx/check-20261231T154000Z"


class RecordedBoardTests(Sandbox):
    """Task 1.2 on the board's own files, as `check --record` kept them on 2026-12-31.

    Each test changes one thing of the record and nothing else. What the
    record cannot hold is made up as before: the free disk, which is asked
    of the file system, the container runtime, and the model files. The
    program `nvpmodel` is not recorded, so the mode is read from the status
    file alone.
    """

    def board(self, mode, tool=False, status=True):
        if self.root.exists():
            shutil.rmtree(self.root)
        shutil.copytree(RECORD / "files", self.root)
        self.put("/test/disk_free_bytes", 17_500_000_000)
        if mode != "15W" or not status or tool:
            self.mode(mode, tool, status)

    def mode(self, name, tool=False, status=True):
        """Another mode of the board's own list, by its number in the status file."""
        modes = {found: number for number, found in llm_hosts.power_modes(
            self.recorded_board(), self.config["system_files"]).items()}
        (self.root / "var/lib/nvpmodel/status").unlink(missing_ok=True)
        if status:
            self.put("/var/lib/nvpmodel/status", "pmode:{:04d}\n".format(modes[name]))
        self.assertFalse(tool, "the record has no nvpmodel program")

    def recorded_board(self):
        os.environ["LLM_HOSTS_TEST_ROOT"] = str(self.root)
        self.addCleanup(os.environ.pop, "LLM_HOSTS_TEST_ROOT", None)
        return llm_hosts.Board()

    def add_mode(self, number, name):
        """A mode that this board's list does not have, in the list's own form."""
        path = self.root / "etc/nvpmodel.conf"
        path.write_text(path.read_text().replace(
            "< PM_CONFIG", "< POWER_MODEL ID={} NAME={} >\n< PM_CONFIG".format(number, name)))
        self.put("/var/lib/nvpmodel/status", "pmode:{:04d}\n".format(number))

    def test_record_is_whole_and_names_nobody(self):
        files = tree(RECORD / "files")
        self.assertEqual(len(files), 74)
        for path in sorted(files) + ["../report.json"]:
            text = (RECORD / "files" / path).read_text()
            self.assertEqual(llm_hosts.private_parts(text), [], path)
            self.assertIsNone(re.search(r"\b\d{1,3}(\.\d{1,3}){3}\b|serial", text, re.I), path)
            self.assertEqual(llm_hosts.text_for_record("/" + path, text, self.config["system_files"]), text, path)

    def test_report_from_the_recorded_files_is_the_one_made_on_the_board(self):
        recorded = json.loads((RECORD / "report.json").read_text())
        self.assertEqual(recorded["refusals"], [])
        report, refusals = llm_hosts.board_report(self.recorded_board(), self.config, None)
        self.assertEqual(refusals, [])
        for key in ("l4t", "power_mode", "power_modes", "input_millivolt", "input_milliamp", "temperature_c",
                    "gpu", "cpu", "memory_free_mb", "throttle"):
            self.assertEqual(report[key], recorded["report"][key], key)
        self.assertEqual(report["power_mode_read_from"], {"status file": "15W"})
        # What task 2.4 wants of the report, as the board gave it.
        told = recorded["report"]
        self.assertEqual((told["l4t"], told["power_mode"], told["power_modes"]),
                         ("36.4.7", "15W", ["MAXN", "10W", "15W", "25W"]))
        self.assertEqual((told["input_millivolt"], told["input_milliamp"]), (5064, 1016))
        self.assertEqual((told["memory_mhz"], told["disk_free_gb"]), ("not measured", 17.5))
        self.assertEqual(told["runtime"], {"nvidia": True, "version": "29.4.2"})
        self.assertEqual((told["gpu"]["units_in_use"], told["cpu"]["online"]), (2, 4))

    def test_check_reports_the_board_as_found(self):
        done = self.check()
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        for word in ("l4t: 36.4.7", "power_mode: 15W", "['MAXN', '10W', '15W', '25W']", "input_millivolt: 5064",
                     "input_milliamp: 1016", "memory_mhz: not measured", "disk_free_gb: 17.5", "nvidia: True",
                     "units_in_use: 2", "hz_max: 612000000", "khz_max: 1984000", "online: 4",
                     "tj-thermal: 49.343", "cv0-thermal: 46.906", "soc1-thermal: 49.718", "oc3_event_cnt: 0",
                     "cooling cooling_device4 gpu-throttle-alert: 0", "memory_free_mb: 13123"):
            self.assertIn(word, done.stdout)
        self.assertNotIn("pwm-fan", done.stdout, "the fan's state is no sign of throttling")

    def test_logger_line_gives_the_memory_rate(self):
        self.fresh_logger()
        self.assertIn("memory_mhz: 2133", self.check().stdout)

    def test_modes_of_the_boards_list_up_to_25_watts_may_start_a_host(self):
        for mode in ("10W", "15W", "25W"):
            with self.subTest(mode=mode):
                self.mode(mode)
                self.assert_host_allowed()

    def test_maxn_of_the_boards_list_starts_no_host(self):
        self.mode("MAXN")
        self.assert_no_host("the board is in the MAXN mode", "no power budget")

    def test_40_watts_and_maxn_super_start_no_host(self):
        # This board's list has neither; its flash is not a "Super" one. So a
        # heading of the list's form is added to the record for each.
        for number, (mode, why) in enumerate((("40W", "above 25 W"), ("MAXN_SUPER", "no power budget")), 4):
            with self.subTest(mode=mode):
                self.add_mode(number, mode)
                self.assert_no_host("the board is in the {} mode".format(mode), why)

    def test_unknown_mode_starts_no_host(self):
        self.put("/var/lib/nvpmodel/status", "pmode:0004\n")
        self.assert_no_host("mode 4 of an unknown list")
        self.add_mode(4, "30W")
        self.assert_no_host("the mode '30W', which is unknown here")
        (self.root / "var/lib/nvpmodel/status").unlink()
        self.assert_no_host("the power mode is unknown: it cannot be read")
        self.board("15W")
        (self.root / "etc/nvpmodel.conf").unlink()
        self.assert_no_host("mode 2 of an unknown list")

    def test_current_that_cannot_be_read_starts_no_host(self):
        for name in ("curr1_input", "in1_input", "in1_label"):
            with self.subTest(file=name):
                self.board("15W")
                (self.root / "sys/class/hwmon/hwmon1" / name).unlink()
                self.assert_no_host("input current or voltage (VDD_IN) cannot be read")
        for text in ("", "not a number\n", "0\n", "-1016\n"):
            with self.subTest(text=text):
                self.board("15W")
                self.put("/sys/class/hwmon/hwmon1/curr1_input", text)
                self.assert_no_host("input current or voltage (VDD_IN) cannot be read")
        self.board("15W")
        self.assert_host_allowed()

    def test_too_little_disk_starts_no_host(self):
        self.put("/test/disk_free_bytes", 1_900_000_000)
        self.assert_no_host("too little disk: 1.9 GB free, 2 GB are needed")
        # As on the visit: 17.5 GB free and no image yet. The owner made room before the image was fetched.
        self.board("15W")
        self.images({})
        self.assert_no_host("too little disk: 17.5 GB free, 26 GB are needed before the image is fetched",
                            "the image is not on the board")

    def test_wrong_image_checksum_starts_no_host(self):
        image = self.config["hosts"]["llama.cpp-b8708"]["image"]
        other = image.split("@")[0] + "@sha256:" + "0" * 64
        self.images({image: {"RepoDigests": [other], "Size": 13_111_909_751}})
        self.assert_no_host("the image on the board has another checksum than the pinned")

    def test_wrong_model_checksum_starts_no_host(self):
        name = "granite-4.0-350m-bf16.gguf"
        good = (self.models / name).read_bytes()
        (self.models / name).write_bytes(good[:-1] + b"X")
        self.assert_no_host("model file {} has another checksum than the pinned one".format(name))
        (self.models / name).write_bytes(good)
        self.assert_host_allowed()

    def test_check_writes_nothing_outside_its_result_directory(self):
        self.fresh_logger()
        for words, code in (((), 0), ((self.setup,), 0), (("--record",), 0), ((self.setup, "--record"), 0)):
            with self.subTest(words=words):
                before = tree(self.box)
                done = self.check(*words)
                self.assertEqual(done.returncode, code, done.stdout + done.stderr)
                after = tree(self.box)
                new = sorted(set(after) - set(before) - {"runtime/calls.jsonl", "runtime/sessions.jsonl"})
                self.assertTrue(all(path.startswith("out/check-") for path in new), new)
                self.assertEqual(bool(new), "--record" in words)
                for log in ("runtime/calls.jsonl", "runtime/sessions.jsonl"):
                    after.pop(log, None)
                    before.pop(log, None)
                self.assertEqual({k: v for k, v in after.items() if k in before}, before)
                if new:
                    shutil.rmtree(self.out)
        self.mode("MAXN")
        before = tree(self.box)
        self.assertEqual(self.check(self.setup).returncode, 1)
        self.assertEqual({k: v for k, v in tree(self.box).items() if not k.startswith("runtime/")},
                         {k: v for k, v in before.items() if not k.startswith("runtime/")})
        self.assertEqual(tree(RECORD), self.record_before, "the test changed the committed record")

    def setUp(self):
        self.record_before = tree(RECORD)
        super().setUp()

    def test_record_of_the_record_is_the_record(self):
        done = self.check("--record")
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        again = next(self.out.glob("check-*"))
        kept = tree(again / "files")
        kept.pop("test/disk_free_bytes")  # the test's stand-in for the question to the file system
        self.assertEqual(kept, tree(RECORD / "files"))

    def test_file_whose_notice_forbids_copies_is_not_recorded_whole(self):
        notice = "# Copyright (c) 2021, SOMEBODY.  All rights reserved.\n# Any reproduction is strictly prohibited.\n"
        modes = (self.root / "etc/nvpmodel.conf").read_text().split("\n", 2)[2]
        self.put("/etc/nvpmodel.conf", notice + "# < POWER_MODEL ID=id_num NAME=mode_name >\n"
                 + modes.replace(">\n", ">\nCPU_ONLINE CORE_0 1\nGPU MAX_FREQ 612000000\n"))
        self.put("/etc/nv_tegra_release", notice + (self.root / "etc/nv_tegra_release").read_text())
        done = self.check("--record")
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        self.assertIn("not recorded, its notice forbids copies: /etc/nv_tegra_release", done.stdout)
        again = next(self.out.glob("check-*"))
        self.assertFalse((again / "files/etc/nv_tegra_release").exists())
        self.assertEqual((again / "files/etc/nvpmodel.conf").read_text(), (RECORD / "files/etc/nvpmodel.conf").read_text())
        self.assertIn("power_mode: 15W", done.stdout)


class LimitTests(unittest.TestCase):
    """The decision to stop, look by look. Task 1.3, "each limit passed"."""

    def setUp(self):
        self.limits = llm_hosts.Limits(llm_hosts.limits({}))

    def look(self, at, milliamp=2000, millivolt=5000, temperature=50000):
        return self.limits.passed({
            "time": at, "milliamp": milliamp, "millivolt": millivolt, "temperature_mc": temperature,
            "milliwatt": None if None in (milliamp, millivolt) else milliamp * millivolt // 1000})

    def test_current(self):
        self.assertIsNone(self.look(0, milliamp=4800))
        self.assertIn("4.80 A, above 4.8 A", self.look(1, milliamp=4801))

    def test_temperature(self):
        self.assertIsNone(self.look(0, temperature=84999))
        self.assertIn("chip at 85.0 C", self.look(1, temperature=85000))

    def test_power_must_stay_above_for_5_seconds(self):
        over = {"milliamp": 4700, "millivolt": 5400}  # 25.4 W
        for at in (0, 1, 2, 3, 4, 4.9):
            self.assertIsNone(self.look(at, **over), at)
        self.assertIn("module drew 25.4 W, above 25 W for 5 s", self.look(5, **over))

    def test_power_below_in_between_starts_the_5_seconds_again(self):
        over = {"milliamp": 4700, "millivolt": 5400}
        for at in (0, 1, 2, 3, 4):
            self.assertIsNone(self.look(at, **over))
        self.assertIsNone(self.look(4.5, milliamp=4600, millivolt=5400))  # 24.8 W
        for at in (5, 6, 7, 8, 9, 9.9):
            self.assertIsNone(self.look(at, **over), at)
        self.assertIsNotNone(self.look(10, **over))

    def test_exactly_25_watts_is_not_above(self):
        for at in range(20):
            self.assertIsNone(self.look(at, milliamp=4000, millivolt=6250))

    def test_sensor_that_goes_away_stops_the_host(self):
        self.assertIn("can no longer be read", self.look(0, milliamp=None))
        self.assertIn("can no longer be read", self.look(0, millivolt=None))
        self.assertIn("temperature can no longer be read", self.look(0, temperature=None))


class RunTests(Sandbox):
    """Task 1.3."""

    def test_good_run(self):
        self.scenario(tokens=ANSWER[:-1], token_seconds=0.03, prompt_seconds=0.06)
        self.fresh_logger()
        done = self.run_setup(code=0)
        result = self.result()
        self.assertEqual((result["status"], result["simulated"], result["system"]), ("ok", True, "llama.cpp"))
        self.assertEqual([run["counted"] for run in result["runs"]], [False] + [True] * 5)
        for run in result["runs"]:
            self.assertEqual((run["status"], run["tokens"], run["first_difference"]), ("ok", ANSWER, None))
            # End token counted: the host stopped at it without sending its id.
            self.assertEqual(run["end_token"], "implied by the stop reason")
            engine, client = run["engine"], run["client"]
            self.assertEqual((engine["prompt_tokens"], engine["answer_tokens"], engine["answer_steps"]), (37, 8, 7))
            self.assertEqual((client["prompt_tokens"], client["answer_tokens"], client["answer_steps"]), (37, 8, 7))
            # Rate from counts and times: 7 steps, not the host's 8 tokens over 7 steps.
            # The times in the file are rounded to a thousandth of a millisecond,
            # which moves a rate of some hundred tokens/s by up to 0.01.
            self.assertAlmostEqual(engine["answer_rate"], 7000 / engine["answer_ms"], delta=0.02)
            self.assertAlmostEqual(engine["prompt_rate"], 37000 / engine["prompt_ms"], delta=0.02)
            self.assertLess(engine["answer_rate"], 8000 / engine["answer_ms"] * 0.9)
            # The two kinds of time stay apart, and fit each other.
            self.assertNotEqual(engine["source"], client["source"])
            self.assertGreaterEqual(client["prompt_ms"], engine["prompt_ms"])
            self.assertGreaterEqual(client["answer_ms"] + 5, engine["answer_ms"])
            self.assertLess(client["answer_ms"], engine["answer_ms"] + 1000)
            self.assertEqual(run["seen"]["gpu_mhz"], [306.0])
            self.assertEqual(run["seen"]["cpu_mhz"], [1190.4])
            self.assertEqual(run["seen"]["memory_mhz"], [2133])
            self.assertEqual(run["seen"]["throttle"], "none")
            self.assertEqual((run["seen"]["temperature_c_max"], run["seen"]["current_a_max"]), (41.5, 1.2))
        self.assertEqual(result["board"]["power_mode"], "15W")
        self.assertEqual(result["host"]["image"], self.config["hosts"]["llama.cpp-b8708"]["image"])
        self.assertEqual(result["host"]["image_bytes"], 15_000_000_000)
        self.assertEqual(result["model"]["files"]["granite-4.0-350m-bf16.gguf"]["sha256"],
                         self.config["models"]["granite-350m-bf16-gguf-ibm"]["files"]["granite-4.0-350m-bf16.gguf"]["sha256"])
        self.assertGreater(len(result["looks"]["rows"]), 5)
        self.assertTrue(result["host_removed"])
        self.assertIn("result: ", done.stdout)
        # What the host was sent: the recorded ids, greedy, no reuse.
        for request in self.requests():
            body = request["body"]
            self.assertEqual((request["path"], body["prompt"]), ("/completion", REFERENCE["prompt_ids"]))
            self.assertEqual((body["cache_prompt"], body["temperature"], body["top_k"], body["n_predict"]),
                             (False, 0, 1, 128))
        self.assertEqual(len(self.requests()), 6)

    def test_host_is_started_pinned_read_only_and_local(self):
        self.run_setup(code=0)
        (start,) = self.started()
        image = self.config["hosts"]["llama.cpp-b8708"]["image"]
        for words in (["--pull", "never"], ["--network", "host"], ["--runtime", "nvidia"],
                      ["--volume", str(self.models) + ":/models:ro"], ["--host", "127.0.0.1"],
                      [image, "llama-server", "--offline"], ["-ngl", "99"]):
            at = start.index(words[0])
            self.assertEqual(start[at:at + len(words)], words)
        self.assertNotIn("--privileged", start)

    def test_only_its_own_container_is_stopped(self):
        (self.state / "containers").mkdir()
        other = subprocess.Popen(["sleep", "60"])
        self.addCleanup(other.wait)
        self.addCleanup(other.kill)
        (self.state / "containers/somebody-elses").write_text(str(other.pid))
        self.run_setup(code=0)
        own = self.started()[0][self.started()[0].index("--name") + 1]
        self.assertTrue(own.startswith("llm-hosts-"))
        ending = [call for call in self.calls() if call[0] in ("kill", "stop", "rm")]
        self.assertEqual([call[0] for call in ending], ["stop", "rm"])
        self.assertEqual({call[-1] for call in ending}, {own})
        self.assertIsNone(other.poll(), "the other container still runs")
        self.assertEqual([p.name for p in (self.state / "containers").iterdir() if p.suffix != ".log"],
                         ["somebody-elses"])

    def test_run_writes_only_into_the_result_directory(self):
        before = tree(self.box)
        self.run_setup(code=0)
        after = tree(self.box)
        new = sorted(path for path in set(after) - set(before) if not path.startswith("runtime/"))
        self.assertEqual(new, ["out/{}.host.log".format(self.setup), "out/{}.json".format(self.setup)])
        self.assertEqual({k: v for k, v in after.items() if k in before and not k.startswith("runtime/")},
                         {k: v for k, v in before.items() if not k.startswith("runtime/")})

    def test_empty_first_event_ends_no_time(self):
        self.scenario(tokens=ANSWER[:-1], empty_first_event=True, prompt_seconds=0.25)
        self.run_setup(code=0)
        for run in self.result()["runs"]:
            self.assertGreaterEqual(run["client"]["prompt_ms"], 250)
            self.assertEqual(run["client"]["answer_steps"], 7)

    def test_end_token_that_is_sent_is_counted_once(self):
        self.scenario(tokens=ANSWER[:-1], send_end_token=True)
        self.run_setup(code=0)
        run = self.result()["runs"][1]
        self.assertEqual((run["tokens"], run["end_token"], run["engine"]["answer_steps"]), (ANSWER, "sent", 7))

    def test_answer_cut_at_the_limit_has_no_end_token(self):
        self.scenario(tokens=ANSWER[:-1], end="limit")
        self.run_setup(code=2)
        run = self.result()["runs"][1]
        self.assertEqual((run["status"], run["end_token"], run["first_difference"]), ("failed", "none", 7))

    def test_wrong_token_fails_the_setup(self):
        wrong = ANSWER[:3] + [4242] + ANSWER[4:-1]
        self.scenario(tokens=wrong)
        done = self.run_setup(code=2)
        result = self.result()
        self.assertEqual(result["status"], "failed")
        self.assertEqual(result["reason"], "token 3 is 4242, the reference has {}".format(ANSWER[3]))
        self.assertEqual({run["first_difference"] for run in result["runs"]}, {3})
        self.assertIn("failed", done.stdout)

    def test_one_wrong_answer_among_right_ones_fails_the_setup(self):
        self.scenario(tokens=ANSWER[:-1], tokens_at={"4": ANSWER[:5]})
        self.run_setup(code=2)
        result = self.result()
        self.assertEqual([run["status"] for run in result["runs"]], ["ok"] * 3 + ["failed"] + ["ok"] * 2)
        self.assertEqual(result["status"], "failed")

    def rounding(self, gap, margin, second=4242, said=4242):
        top = [[{"id": token, "logit": 30.0}, {"id": 1, "logit": 10.0}] for token in ANSWER]
        top[3] = [{"id": ANSWER[3], "logit": 20.0}, {"id": second, "logit": 20.0 - gap}]
        # The committed reference has a margin of its own: None takes it away.
        more = {"step_top_logits": top, "rounding_margin": margin}
        self.reference(**more)
        self.scenario(tokens=ANSWER[:3] + [said] + ANSWER[4:-1])
        self.run_setup()
        return self.result()

    def test_close_second_choice_differs_by_rounding(self):
        result = self.rounding(gap=0.02, margin=0.05)
        self.assertEqual(result["status"], "ok")
        self.assertEqual({(run["status"], run["first_difference"]) for run in result["runs"]},
                         {("differs by rounding", 3)})
        self.assertIn("second choice", result["runs"][1]["reason"])

    def test_second_choice_outside_the_margin_fails(self):
        self.assertEqual(self.rounding(gap=0.05, margin=0.05)["status"], "failed")
        self.assertEqual(self.result()["runs"][1]["status"], "failed")

    def test_token_that_is_not_the_second_choice_fails(self):
        self.assertEqual(self.rounding(gap=0.02, margin=0.05, second=777)["status"], "failed")

    def test_without_a_committed_margin_nothing_differs_by_rounding(self):
        self.assertEqual(self.rounding(gap=0.02, margin=None)["status"], "failed")

    def test_engine_times_missing(self):
        self.scenario(tokens=ANSWER[:-1], timings="missing")
        self.run_setup(code=0)
        run = self.result()["runs"][1]
        self.assertEqual(run["engine"], {"missing": "the host gave no times of its own"})
        self.assertEqual((run["status"], run["client"]["answer_steps"]), ("ok", 7))

    def test_engine_that_counts_otherwise_gives_no_engine_rate(self):
        self.scenario(tokens=ANSWER[:-1], timings="other_answer_count")
        self.run_setup(code=0)
        run = self.result()["runs"][1]
        self.assertEqual(run["engine"], {"missing": "the engine counts 7 answer tokens, the client 8"})

    def test_reused_prompt_fails_the_run(self):
        self.scenario(tokens=ANSWER[:-1], timings="other_prompt_count")
        self.run_setup(code=2)
        self.assertIn("the engine worked on 32 prompt tokens, 37 were sent", self.result()["reason"])

    def test_host_without_token_ids_fails_the_run(self):
        self.scenario(tokens=ANSWER[:-1], no_token_ids=True, end="limit")
        self.run_setup(code=2)
        self.assertEqual(self.result()["reason"], "the host sent no token ids")

    def limit_passed(self, path, text, reason):
        self.scenario(tokens=ANSWER[:-1], at={"request": 3, "token_seconds": 2.0,
                                              "write": {str(self.root / path.lstrip("/")): text}})
        begun = time.monotonic()
        done = self.run_setup(code=2)
        self.assertLess(time.monotonic() - begun, 8.0, "the host was not stopped at once")
        result = self.result()
        self.assertEqual(result["status"], "stopped")
        self.assertIn(reason, result["reason"])
        self.assertEqual([run["status"] for run in result["runs"]], ["ok", "ok", "stopped"])
        self.assertIn(reason, result["runs"][2]["reason"])
        own = self.started()[0][self.started()[0].index("--name") + 1]
        self.assertIn(["kill", own], self.calls())
        self.assertTrue(result["host_removed"])
        self.assertEqual([p for p in (self.state / "containers").iterdir() if p.suffix != ".log"], [])
        self.assertIn("stopped", done.stdout)
        return result

    def test_current_limit_stops_the_host(self):
        result = self.limit_passed("/sys/class/hwmon/hwmon1/curr1_input", "4900\n", "input current 4.90 A, above 4.8 A")
        self.assertEqual(result["runs"][2]["seen"]["current_a_max"], 4.9)

    def test_temperature_limit_stops_the_host(self):
        self.limit_passed("/sys/class/thermal/thermal_zone1/temp", "85500\n", "chip at 85.5 C, limit 85 C")

    def test_power_limit_stops_the_host(self):
        # 5.6 V x 4.7 A = 26.3 W, below the current limit.
        self.put("/sys/class/hwmon/hwmon1/curr1_input", "4700\n")
        self.limit_passed("/sys/class/hwmon/hwmon1/in1_input", "5600\n", "module drew 26.3 W, above 25 W")

    def test_sensor_that_goes_away_stops_the_host(self):
        self.limit_passed("/sys/class/hwmon/hwmon1/curr1_input", "\n", "can no longer be read")

    def test_logger_file_missing_or_old_gives_no_memory_rate(self):
        self.run_setup(code=0)
        result = self.result()
        self.assertEqual(result["board"]["memory_mhz"], "not measured")
        self.assertEqual(result["board"]["memory_mhz_why"], "the logger's file is missing")
        self.assertEqual({str(run["seen"]["memory_mhz"]) for run in result["runs"]}, {"not measured"})
        (self.out / (self.setup + ".json")).unlink()
        self.fresh_logger()
        os.utime(self.logger, (time.time() - 60, time.time() - 60))
        self.run_setup(code=0)
        result = self.result()
        self.assertIn("the logger's file is old", result["board"]["memory_mhz_why"])
        self.assertEqual({str(run["seen"]["memory_mhz"]) for run in result["runs"]}, {"not measured"})

    def test_host_that_dies_at_the_start(self):
        self.scenario(start="die")
        self.run_setup(code=2)
        result = self.result()
        self.assertEqual((result["status"], result["reason"], result["runs"]),
                         ("failed", "the host died before it answered", []))
        self.assertTrue(result["host_removed"])
        self.assertIn("cannot load the model", (self.out / (self.setup + ".host.log")).read_text())

    def test_host_that_never_answers(self):
        self.scenario(start="never_ready")
        self.run_setup(code=2)
        self.assertEqual(self.result()["reason"], "the host did not answer within 3 s")
        self.assertEqual([p for p in (self.state / "containers").iterdir() if p.suffix != ".log"], [])

    def test_host_that_dies_during_a_request(self):
        self.scenario(tokens=ANSWER[:-1], die_at=3)
        self.run_setup(code=2)
        result = self.result()
        self.assertEqual((result["status"], result["reason"]), ("failed", "the host died during the request"))
        self.assertEqual([run["status"] for run in result["runs"]], ["ok", "ok", "failed"])
        self.assertTrue(result["host_removed"])

    def test_runtime_that_does_not_start_the_host(self):
        self.settings(run_error="docker: Error response from daemon: unknown runtime, see " + SOMEBODYS_HOME + "/log")
        done = self.run_setup(code=2)
        self.assertIn(SOMEBODYS_HOME + "/log", done.stderr)
        self.assertNotIn("somebody", (self.out / (self.setup + ".json")).read_text())

    def test_throttled_run_does_not_count(self):
        self.scenario(tokens=ANSWER[:-1], token_seconds=0.04, at={
            "request": 3, "write": {str(self.root / "sys/class/hwmon/hwmon2/oc1_event_cnt"): "1\n"}})
        self.run_setup(code=0)
        runs = self.result()["runs"]
        self.assertEqual((runs[2]["status"], runs[2]["reason"]), ("not counted", "throttled: oc1_event_cnt rose"))
        self.assertEqual([run["status"] for run in runs[:2]], ["ok", "ok"])
        self.assertEqual(runs[5]["status"], "ok", "the counter stays up; later runs are not blamed for it")

    def test_cooling_state_that_rises_is_a_sign_of_throttling(self):
        self.scenario(tokens=ANSWER[:-1], token_seconds=0.04, at={
            "request": 5, "write": {str(self.root / "sys/class/thermal/cooling_device1/cur_state"): "1\n"}})
        self.run_setup(code=0)
        runs = self.result()["runs"]
        self.assertEqual([run["status"] for run in runs[:4]], ["ok"] * 4)
        self.assertEqual(runs[4]["status"], "not counted")
        self.assertIn("cpu-hot", runs[4]["reason"])

    def test_cpu_run_needs_an_idle_gpu(self):
        self.setup = "llama-cpu1-A-recorded"
        self.mode("25W")
        self.run_setup(code=0)
        self.assertEqual(self.result()["path"], "CPU, 1 thread")
        start = self.started()[0]
        at = start.index("--device")
        self.assertEqual(start[at:at + 9], ["--device", "none", "--no-op-offload", "-ngl", "0", "-t", "1", "-tb", "1"])
        (self.out / (self.setup + ".json")).unlink()
        self.put("/sys/devices/platform/gpu.0/load", "37\n")
        self.run_setup(code=2)
        self.assertEqual(self.result()["reason"], "a CPU run, but the GPU's load was 37.0")
        (self.out / (self.setup + ".json")).unlink()
        (self.root / "sys/devices/platform/gpu.0/load").unlink()
        self.run_setup(code=2)
        self.assertEqual(self.result()["reason"], "a CPU run, but the GPU's load was not measured")

    def test_all_cores_means_the_cores_online(self):
        self.setup = "llama-cpuall-A-recorded"
        self.mode("25W")
        self.run_setup(code=0)
        self.assertEqual(self.result()["path"], "CPU, all 4 cores")
        start = self.started()[0]
        self.assertEqual(start[start.index("-t"):][:2], ["-t", "4"])

    def test_port_in_use_starts_no_host(self):
        with socket.socket() as other:
            other.bind(("127.0.0.1", self.config["hosts"]["llama.cpp-b8708"]["port"]))
            other.listen()
            self.assert_refused(self.run_setup(), "something already listens", "left alone")
        self.assertEqual(self.started(), [])

    def test_existing_result_is_not_overwritten(self):
        self.out.mkdir()
        (self.out / (self.setup + ".json")).write_text("{}")
        self.assert_refused(self.run_setup(), "no run is overwritten")
        self.assertEqual(self.calls(), [])
        self.assertEqual((self.out / (self.setup + ".json")).read_text(), "{}")

    def test_interrupted_run_still_removes_its_host(self):
        self.scenario(tokens=ANSWER[:-1], token_seconds=1.0)
        script = subprocess.Popen(self.command("run", self.setup, *self.paths()), env=self.environment(),
                                  cwd=self.box / "cwd", stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        deadline = time.monotonic() + 20
        while not (self.state / "requests.jsonl").exists() and time.monotonic() < deadline:
            time.sleep(0.05)
        script.send_signal(signal.SIGTERM)
        script.communicate(timeout=20)
        self.assertEqual(script.returncode, 2)
        result = self.result()
        self.assertIn("interrupted", result["reason"])
        self.assertTrue(result["host_removed"])
        self.assertEqual([p for p in (self.state / "containers").iterdir() if p.suffix != ".log"], [])

    def test_vllm_times_come_from_its_metrics(self):
        self.setup = "vllm-gpu-A-recorded"
        self.mode("25W")
        self.scenario(tokens=ANSWER[:-1], token_seconds=0.03, send_end_token=True)
        self.run_setup(code=0)
        result = self.result()
        self.assertEqual(result["system"], "vLLM")
        for run in result["runs"]:
            self.assertEqual((run["status"], run["tokens"], run["end_token"]), ("ok", ANSWER, "sent"))
            self.assertIn("/metrics", run["engine"]["source"])
            self.assertEqual((run["engine"]["answer_steps"], run["client"]["answer_steps"]), (7, 7))
            self.assertAlmostEqual(run["engine"]["answer_rate"], 7000 / run["engine"]["answer_ms"], delta=0.02)
        body = self.requests()[0]["body"]
        self.assertEqual((self.requests()[0]["path"], body["prompt"], body["temperature"], body["max_tokens"]),
                         ("/v1/completions", REFERENCE["prompt_ids"], 0, 128))
        start = self.started()[0]
        for word in ("--no-enable-prefix-caching", "bfloat16", "VLLM_NO_USAGE_STATS=1", "HF_HUB_OFFLINE=1"):
            self.assertIn(word, start)

    def test_vllm_without_usable_metrics_has_client_times_only(self):
        self.setup = "vllm-gpu-A-recorded"
        self.mode("25W")
        for metrics, why in (("missing", "has no prefill and decode times"), ("long", "longer than the client's")):
            with self.subTest(metrics=metrics):
                self.scenario(tokens=ANSWER[:-1], metrics=metrics)
                self.run_setup(code=0)
                run = self.result()["runs"][1]
                self.assertIn(why, run["engine"]["missing"])
                self.assertEqual(run["client"]["answer_steps"], 7)
                (self.out / (self.setup + ".json")).unlink()


class SerialAndTableTests(Sandbox):
    """Task 1.4."""

    def log(self, name="boot.log", prompt=None, answer=None, more="", text=SERIAL_LOG + SERIAL_LOG_GPU):
        path = self.box / name
        path.write_text(text.format(prompt=prompt or REFERENCE["prompt_ids"], answer=answer or ANSWER[:-1]) + more)
        return str(path)

    def serial(self, setup, *logs, more=()):
        return self.script("serial", setup, *logs, "--out", str(self.out), *more)

    def tables(self, *more):
        return self.script("tables", str(self.out), *more)

    def host_result(self, setup="llama-gpu-0-recorded", **scenario):
        """A host's result as `run` writes it, taken for a real one."""
        self.scenario(**dict({"tokens": ANSWER[:-1]}, **scenario))
        self.run_setup(setup)
        path = self.out / (setup + ".json")
        result = json.loads(path.read_text())
        result["simulated"] = False
        path.write_text(json.dumps(result))
        (self.out / (setup + ".host.log")).unlink(missing_ok=True)
        return result

    def test_serial_log_becomes_a_result(self):
        done = self.serial("smallaios-cpu-recorded", self.log(), more=("--version", "0123abc"))
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        result = self.result("smallaios-cpu-recorded")
        self.assertEqual((result["system"], result["status"], result["version"], result["path"]),
                         ("SmallAIOS", "ok", "0123abc", "CPU, 1 core"))
        (run,) = result["runs"]
        self.assertEqual((run["status"], run["tokens"], run["end_token"]),
                         ("ok", ANSWER, "implied by the end's reason: the model ended it"))
        self.assertEqual(run["client"], {"missing": "none: no network driver"})
        self.assertEqual(run["log_sha256"], hashlib.sha256((self.box / "boot.log").read_bytes()).hexdigest())
        engine = run["engine"]
        self.assertEqual((engine["prompt_tokens"], engine["prompt_ms"], engine["answer_tokens"],
                          engine["answer_steps"], engine["answer_ms"]), (37, 2986, 8, 7, 1143))
        # From counts and times, to three places; beside them what the log prints.
        self.assertEqual((engine["prompt_rate"], engine["answer_rate"]), (12.391, 6.124))
        self.assertEqual((engine["prompt_rate_printed"], engine["answer_rate_printed"]), (12.39, 6.12))
        self.assertEqual(run["seen"]["temperature_c_max"], 32.8)
        self.assertEqual({run["seen"][key] for key in ("gpu_mhz", "memory_mhz", "cpu_mhz")}, {"not measured"},
                         "the looks at the clocks belong to the GPU's answer")
        self.assertEqual((run["seen"]["cpu_cores"], run["seen"]["gpu_units"]), (1, "not used"))
        self.assertEqual(result["model"]["files"]["granite-4.0-350m/model.safetensors"]["sha256"],
                         self.config["models"]["granite-350m-safetensors"]["files"]["granite-4.0-350m/model.safetensors"]["sha256"])

    def test_gpu_setup_reads_the_answer_with_the_gpu(self):
        done = self.serial("smallaios-gpu-recorded", self.log())
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        result = self.result("smallaios-gpu-recorded")
        (run,) = result["runs"]
        self.assertEqual((result["path"], run["status"], run["tokens"], run["end_token"]),
                         ("GPU for the weight matrices, 1 core for the rest", "ok", ANSWER,
                          "implied by the end's reason: Stop"))
        engine = run["engine"]
        self.assertEqual((engine["prompt_tokens"], engine["prompt_ms"], engine["answer_tokens"],
                          engine["answer_steps"], engine["answer_ms"]), (37, 3500, 8, 7, 851))
        # Never the CPU's 12.39 and 6.12, which the log prints once more below the GPU's.
        self.assertEqual((engine["prompt_rate"], engine["answer_rate"]), (10.571, 8.226))
        self.assertEqual((engine["prompt_rate_printed"], engine["answer_rate_printed"]), (10.57, 8.22))
        seen = run["seen"]
        # The last look before the answer and the first after it; the looks further away are not its own.
        self.assertEqual((seen["gpu_mhz"], seen["memory_mhz"], seen["cpu_mhz"], seen["clock_looks"]),
                         ([306.0], [204.0, 665.6], "not measured", 2))
        self.assertEqual((seen["gpu_units"], seen["cpu_cores"], seen["temperature_c_max"]), (4, 1, 35.4))
        self.assertIn("the log does not print", seen["cpu_cores_from"])

    def test_recorded_log_of_the_bare_board(self):
        """The board's own log of 2026-12-31, cut to the kernel's report lines."""
        text = BARE_LOG.read_text()
        self.assertEqual(llm_hosts.private_parts(text), [])
        self.assertIsNone(re.search(r"\b\d{1,3}(\.\d{1,3}){3}\b|serial|[^\x20-\x7e\n]", text, re.I))
        want = {"smallaios-cpu-recorded": ((37, 2985, 8, 7, 1150, 12.395, 6.087, 12.39, 6.08), "the model ended it", 32.8,
                                           ("not measured", "not measured", "not measured"), (1, "not used")),
                "smallaios-gpu-recorded": ((37, 3471, 8, 7, 824, 10.66, 8.495, 10.66, 8.49), "Stop", 35.4,
                                           ([306.0], [204.0, 665.6], "not measured"), (1, 4))}
        for setup, (times, end, heat, clocks, units) in want.items():
            with self.subTest(setup=setup):
                done = self.serial(setup, str(BARE_LOG), more=("--version", "c5e1849"))
                self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
                result = self.result(setup)
                (run,) = result["runs"]
                self.assertEqual((result["status"], run["status"], run["tokens"], run["first_difference"]),
                                 ("ok", "ok", ANSWER, None))
                self.assertEqual(run["end_token"], "implied by the end's reason: " + end)
                engine = run["engine"]
                self.assertEqual(tuple(engine[key] for key in (
                    "prompt_tokens", "prompt_ms", "answer_tokens", "answer_steps", "answer_ms", "prompt_rate",
                    "answer_rate", "prompt_rate_printed", "answer_rate_printed")), times)
                seen = run["seen"]
                self.assertEqual((seen["gpu_mhz"], seen["memory_mhz"], seen["cpu_mhz"]), clocks)
                self.assertEqual((seen["cpu_cores"], seen["gpu_units"], seen["temperature_c_max"]), units + (heat,))
                self.assertEqual(run["client"], {"missing": "none: no network driver"})
                self.assertEqual(run["log_sha256"], hashlib.sha256(BARE_LOG.read_bytes()).hexdigest())

    def test_published_results_and_table_are_made_again(self):
        """Task 2.7: what the page shows comes from the committed files, and comes again."""
        data = REPO / "docs/benchmarks/data/llm-hosts-orin-nx"
        real = json.loads((REPO / "bench/configs/llm-hosts.json").read_text())
        for setup in ("smallaios-cpu-recorded", "smallaios-gpu-recorded"):
            # With the repository's config: the test's own has other model files.
            done = subprocess.run(
                [sys.executable, str(SCRIPT), "serial", setup, str(BARE_LOG), "--version", "c5e1849",
                 "--out", str(self.out)], capture_output=True, text=True, check=False,
                env=self.environment(), cwd=self.box / "cwd", timeout=120)
            self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
            again, published = self.result(setup), json.loads((data / (setup + ".json")).read_text())
            again.pop("date")  # the day `serial` ran
            published.pop("date")
            self.assertEqual(again, published)
        host = json.loads((data / "llama-gpu-0-recorded.json").read_text())
        counted = [run for run in host["runs"] if run["counted"]]
        self.assertEqual((host["status"], host["simulated"], len(host["runs"]), len(counted)), ("ok", False, 6, 5))
        for run in host["runs"]:
            self.assertEqual((run["status"], run["tokens"], run["seen"]["throttle"]), ("ok", ANSWER, "none"))
        self.assertEqual(host["host"]["image"], real["hosts"]["llama.cpp-b8708"]["image"])
        self.assertEqual(host["model"]["files"], real["models"]["granite-350m-bf16-gguf-ibm"]["files"])
        self.assertEqual(host["question"]["reference_sha256"], hashlib.sha256(
            (REPO / "onnx-rt/tests/fixtures/granite-4.0-350m/reference.json").read_bytes()).hexdigest())
        shutil.copy(data / "llama-gpu-0-recorded.json", self.out)
        made = self.tables()
        self.assertEqual(made.returncode, 0, made.stdout + made.stderr)
        self.assertEqual(self.script("tables", str(data)).stdout, made.stdout, "from the committed files as well")
        page = (REPO / "docs/benchmarks/llm-hosts-orin-nx.md").read_text()
        published = page.split("<!-- tables: begin -->\n")[1].split("\n<!-- tables: end -->")[0]
        self.assertEqual(made.stdout.rstrip("\n"), published)
        rows = [line for line in published.splitlines() if line.startswith("| ") and "| System |" not in line]
        self.assertEqual(len(rows), 3)
        self.assertEqual([("single run" in row, "provisional: 7 answer steps" in row) for row in rows],
                         [(True, True), (True, True), (False, True)])
        for word in ("Not at equal clocks: ", "is provisional", "CPU cores / GPU units in use",
                     "GPU / memory / CPU, MHz", "| 1 / 4 | 306 / 204, 665.6 / not measured |",
                     "| 4 online / 2 | 612 / 2133 / 1420.8 |", "none: no network driver",
                     # The rates of the bare board's own record (granite-orin-ga10b.md), to the last digit.
                     "| CPU, 1 core | 12.39 | 6.08 |",
                     "| GPU for the weight matrices, 1 core for the rest | 10.66 | 8.49 |"):
            self.assertIn(word, published)
        # The factors that the page gives come from the table's figures.
        for factor, (theirs, ours) in {"2.1 times (17.77 / 8.49)": (17.77, 8.49), "67 times (710.21 / 10.66)": (710.21, 10.66),
                                       "2.9 times (17.77 / 6.08)": (17.77, 6.08), "57 times (710.21 / 12.39)": (710.21, 12.39)}.items():
            self.assertIn(factor, page)
            self.assertIn("| {:.2f} (".format(theirs), published)
            shown = factor.split(" ")[0]
            self.assertEqual(shown, "{:.1f}".format(theirs / ours) if theirs / ours < 10 else "{:.0f}".format(theirs / ours))

    def test_table_shows_the_rate_that_the_kernel_printed(self):
        # The kernel cuts its milliseconds off and rounds its rate from a finer counter. 7 steps in
        # "824 ms" are 8.4951 tokens/s at most, and less if the time was 824.9 ms: the kernel's 8.49
        # is the more exact figure, and 8.50 would be 0.01 in our own favour.
        log = self.log(text=SERIAL_LOG + SERIAL_LOG_GPU.replace("851 ms, 8.22", "824 ms, 8.49"))
        self.assertEqual(self.serial("smallaios-gpu-recorded", log).returncode, 0)
        engine = self.result("smallaios-gpu-recorded")["runs"][0]["engine"]
        self.assertEqual((engine["answer_rate"], engine["answer_rate_printed"]), (8.495, 8.49))
        row = next(line for line in self.tables().stdout.splitlines() if line.startswith("| SmallAIOS"))
        self.assertEqual(row.split("|")[4].strip(), "8.49")

    def test_rate_that_does_not_fit_its_count_and_time_fails(self):
        """A serial line that lost a character must not give a speed."""
        for setup, old, new in (
                ("smallaios-gpu-recorded", "in 851 ms", "in 51 ms"),        # 137 tokens/s otherwise
                ("smallaios-gpu-recorded", "in 3500 ms", "in 500 ms"),
                ("smallaios-gpu-recorded", "in 851 ms", "in 0 ms"),
                ("smallaios-gpu-recorded", "8.22 tokens/s", "8.2 tokens/s"),
                ("smallaios-gpu-recorded", "8.22 tokens/s", "82.2 tokens/s"),
                ("smallaios-gpu-recorded", "8.22 tokens/s", "8.21 tokens/s"),
                ("smallaios-gpu-recorded", "8.22 tokens/s", "8.24 tokens/s"),
                ("smallaios-gpu-recorded", "10.57 tokens/s;", "unknown tokens/s;"),
                ("smallaios-cpu-recorded", "in 1143 ms", "in 143 ms"),
                ("smallaios-cpu-recorded", "in 2986 ms", "in 296 ms"),
                ("smallaios-cpu-recorded", "ms, 6.12 tokens/s, on", "ms, 6.21 tokens/s, on"),
                ("smallaios-cpu-recorded", "ms, 12.39 tokens/s\n", "ms, 2.39 tokens/s\n")):
            with self.subTest(setup=setup, new=new):
                text = SERIAL_LOG + SERIAL_LOG_GPU
                self.assertEqual(text.count(old), 1)
                if self.out.exists():
                    shutil.rmtree(self.out)
                self.assertEqual(self.serial(setup, self.log(text=text.replace(old, new))).returncode, 2)
                result = self.result(setup)
                self.assertEqual((result["status"], result["reason"]), (
                    "failed", "a rate in the log does not fit the count and the time beside it: the log is damaged"))
                self.assertNotIn("engine", result["runs"][0])
                tables = self.tables().stdout
                self.assertNotIn("| SmallAIOS", tables)
                self.assertIn("### In no speed table", tables)
        # One millisecond more or less is no damage: the kernel cuts the time off.
        # 7 steps in 851.0 to 851.9 ms are 8.216 to 8.226 tokens/s, and in 850.0 to 850.9 ms 8.226 to 8.235.
        for time, rate in (("851", "8.23"), ("850", "8.23"), ("850", "8.24")):
            with self.subTest(time=time, rate=rate):
                shutil.rmtree(self.out)
                log = self.log(text=SERIAL_LOG + SERIAL_LOG_GPU.replace("851 ms, 8.22", time + " ms, " + rate))
                self.assertEqual(self.serial("smallaios-gpu-recorded", log).returncode, 0)

    def test_gpu_step_that_fails_after_the_answer_gives_no_speed(self):
        """As on 2026-12-30: the timed answer was right, then the kernel's step failed and the board went off."""
        failed = "[gpu]  GPU step 10 of 10 FAILED: launch 9265: its mark is 0x5a082400, wanted 0x5a082431"
        for new, why in ((failed, "after the answer the kernel says: " + failed.split("]  ")[1]),
                         ("", "the log ends before the kernel says that its GPU step is done"),
                         # The next boot's lines are not this boot's.
                         ("  SmallAIOS 0.2.1 ready\n[gpu]  GPU step 10 of 10 done",
                          "the log ends before the kernel says that its GPU step is done")):
            with self.subTest(new=new):
                if self.out.exists():
                    shutil.rmtree(self.out)
                log = self.log(text=SERIAL_LOG + SERIAL_LOG_GPU.replace("[gpu]  GPU step 10 of 10 done", new))
                self.assertEqual(self.serial("smallaios-gpu-recorded", log).returncode, 2)
                result = self.result("smallaios-gpu-recorded")
                self.assertEqual((result["status"], result["runs"][0]["status"], result["reason"]),
                                 ("failed", "failed", why))
                self.assertEqual(result["runs"][0]["tokens"], ANSWER, "the answer itself was right")
                tables = self.tables().stdout
                self.assertNotIn("| SmallAIOS", tables)
                self.assertIn("- `smallaios-gpu-recorded`", tables)
                # The CPU's answer of that boot was whole before the GPU was touched.
                self.assertEqual(self.serial("smallaios-cpu-recorded", log).returncode, 0)

    def test_result_whose_printed_rate_does_not_fit_makes_no_table(self):
        self.serial("smallaios-gpu-recorded", self.log())
        path = self.out / "smallaios-gpu-recorded.json"
        result = json.loads(path.read_text())
        result["runs"][0]["engine"]["answer_rate_printed"] = 82.2
        path.write_text(json.dumps(result))
        self.assert_refused(self.tables(), "no tables are made", "a printed rate does not fit its count and time")

    def test_serial_log_with_rates(self):
        more = ("[llm]  CPU rate: 1984.0 MHz\n[llm]  Memory rate: 204 MHz\n[llm]  GPU rate: 306 MHz\n"
                "[llm]  Memory rate: 1600 MHz\n[llm]  CPU rate: 1984.0 MHz\n")
        for setup in ("smallaios-gpu-recorded", "smallaios-cpu-recorded"):
            self.serial(setup, self.log(more=more))
            seen = self.result(setup)["runs"][0]["seen"]
            self.assertEqual((seen["cpu_mhz"], seen["memory_mhz"], seen["gpu_mhz"]),
                             ([1984.0], [204.0, 1600.0], [306.0]), "the lines of task 3.2 come first")

    def test_answer_that_the_model_did_not_end_gets_no_end_token(self):
        log = self.log(text=SERIAL_LOG.replace("the model ended it", "length limit")
                       + SERIAL_LOG_GPU.replace("answer: Stop", "answer: MaxTokens"))
        self.assertEqual(self.serial("smallaios-cpu-recorded", log).returncode, 2)
        result = self.result("smallaios-cpu-recorded")
        self.assertEqual((result["runs"][0]["tokens"], result["reason"]),
                         (ANSWER[:-1], "the log's counts do not fit its tokens"))
        self.assertEqual(self.serial("smallaios-gpu-recorded", log).returncode, 2)
        result = self.result("smallaios-gpu-recorded")
        self.assertEqual((result["runs"][0]["end_token"], result["reason"]),
                         ("none", "the log's counts do not fit its tokens"))
        self.assertNotIn("engine", result["runs"][0])

    def test_end_token_that_the_log_prints_is_counted_once(self):
        self.assertEqual(self.serial("smallaios-gpu-recorded", self.log(answer=ANSWER)).returncode, 0)
        run = self.result("smallaios-gpu-recorded")["runs"][0]
        self.assertEqual((run["tokens"], run["end_token"]), (ANSWER, "sent"))

    def test_log_without_the_gpus_answer_gives_the_gpu_setup_nothing(self):
        log = self.log(text=SERIAL_LOG)
        self.assertEqual(self.serial("smallaios-gpu-recorded", log).returncode, 2)
        result = self.result("smallaios-gpu-recorded")
        self.assertEqual(result["reason"], "the log has no complete answer with the GPU")
        self.assertNotIn("engine", result["runs"][0], "the CPU's times are not taken for the GPU's")
        self.assertEqual(self.serial("smallaios-cpu-recorded", log).returncode, 0)

    def test_list_of_tokens_that_a_line_broke_into_fails(self):
        broken = SERIAL_LOG_GPU.replace("{answer}", "[791, 6864, 3[tick] heartbeat 9 ticks=9000\n15, 9822]")
        self.assertEqual(self.serial("smallaios-gpu-recorded", self.log(text=SERIAL_LOG + broken)).returncode, 2)
        self.assertEqual(self.result("smallaios-gpu-recorded")["reason"], "a list of tokens in the log cannot be read")

    def test_answers_of_two_boots_in_one_log_are_not_mixed(self):
        # The first boot ends before its report; the second is whole.
        first = SERIAL_LOG.split("[llm]  Answer tokens")[0].replace("{prompt}", "[1, 2, 3]")
        log = self.log(text=first + SERIAL_LOG)
        self.assertEqual(self.serial("smallaios-cpu-recorded", log).returncode, 0)
        self.assertEqual(self.result("smallaios-cpu-recorded")["runs"][0]["engine"]["prompt_ms"], 2986)

    def test_one_log_per_boot(self):
        logs = [self.log("boot{}.log".format(n)) for n in range(3)]
        self.assertEqual(self.serial("smallaios-cpu-recorded", *logs).returncode, 0)
        self.assertEqual(len(self.result("smallaios-cpu-recorded")["runs"]), 3)

    def test_serial_log_with_a_wrong_answer_fails(self):
        done = self.serial("smallaios-cpu-recorded", self.log(answer=ANSWER[:5] + [9] + ANSWER[6:-1]))
        self.assertEqual(done.returncode, 2)
        result = self.result("smallaios-cpu-recorded")
        self.assertEqual((result["status"], result["runs"][0]["first_difference"]), ("failed", 5))

    def test_serial_log_of_another_prompt_fails(self):
        self.assertEqual(self.serial("smallaios-cpu-recorded", self.log(prompt=[1, 2, 3])).returncode, 2)
        self.assertIn("another prompt", self.result("smallaios-cpu-recorded")["reason"])

    def test_serial_log_without_an_answer_fails(self):
        log = self.log(text="[llm]  No answer: needs 900 MiB of heap, 100 MiB are free\n{prompt}{answer}")
        self.assertEqual(self.serial("smallaios-cpu-recorded", log).returncode, 2)
        self.assertIn("No answer: needs 900 MiB", self.result("smallaios-cpu-recorded")["reason"])

    def test_serial_log_with_two_answers_needs_a_choice(self):
        log = self.log(more=(SERIAL_LOG + SERIAL_LOG_GPU).format(
            prompt=REFERENCE["prompt_ids"], answer=ANSWER[:-1]).replace("851 ms, 8.22", "799 ms, 8.76").replace(
                "1143 ms, 6.12", "1099 ms, 6.37"))
        for setup, second in (("smallaios-gpu-recorded", 799), ("smallaios-cpu-recorded", 1099)):
            self.assert_refused(self.serial(setup, log), "the log has 2 answers")
            self.assert_refused(self.serial(setup, log, more=("--answer", "3")), "the log has 2 answers, not 3")
            self.assertEqual(self.serial(setup, log, more=("--answer", "2")).returncode, 0)
            self.assertEqual(self.result(setup)["runs"][0]["engine"]["answer_ms"], second)

    def test_serial_and_run_keep_to_their_setups(self):
        self.assert_refused(self.serial("llama-gpu-0-recorded", self.log()), "use `run`")
        self.assert_refused(self.run_setup("smallaios-cpu-recorded"), "use `serial`")

    def test_tables(self):
        self.serial("smallaios-cpu-recorded", *[self.log("boot{}.log".format(n)) for n in range(3)])
        self.serial("smallaios-gpu-recorded", self.log())
        self.host_result()
        first = self.tables()
        self.assertEqual(first.returncode, 0, first.stdout + first.stderr)
        text = first.stdout
        self.assertIn("### Recorded question, BF16, Linux as found", text)
        self.assertIn("Not at equal clocks", text)
        self.assertIn("provisional", text)
        self.assertIn("| System | Path | Engine: prompt | Engine: answer | Client: prompt | Client: answer |", text)
        rows = {line.split("|")[1].strip() + "/" + line.split("|")[2].strip(): [c.strip() for c in line.split("|")]
                for line in text.splitlines() if line.startswith("| ") and "System" not in line}
        cpu = rows["SmallAIOS/CPU, 1 core"]
        self.assertEqual(cpu[3:11], ["12.39 (12.39 to 12.39)", "6.12 (6.12 to 6.12)", "none: no network driver",
                                     "none: no network driver", "3", "1 / not used",
                                     "not measured / not measured / not measured",
                                     "provisional: 7 answer steps"])
        gpu = rows["SmallAIOS/GPU for the weight matrices, 1 core for the rest"]
        self.assertEqual((gpu[3], gpu[4], gpu[7], gpu[8], gpu[9]),
                         ("10.57", "8.22", "1", "1 / 4", "306 / 204, 665.6 / not measured"))
        self.assertIn("single run", gpu[10])
        self.assertIn("provisional: 7 answer steps", gpu[10])
        self.assertNotIn("single run", cpu[10])
        host = rows["llama.cpp b8708, CUDA 12.6, L4T r36.4/GPU"]
        self.assertEqual(host[7], "5")
        self.assertRegex(host[3], r"^\d+\.\d\d \(\d+\.\d\d to \d+\.\d\d\)$")
        self.assertRegex(host[5], r"^\d+\.\d\d \(")
        self.assertNotEqual(host[4], host[6], "engine and client times are two columns")
        self.assertEqual((host[8], host[9]), ("4 online / 2", "306 / not measured / 1190.4"))
        # Made again, they are the same.
        self.assertEqual(self.tables().stdout, text)

    def test_failed_run_is_in_no_speed_table(self):
        self.serial("smallaios-cpu-recorded", self.log())
        self.host_result(tokens=ANSWER[:2] + [5] + ANSWER[3:-1])
        text = self.tables().stdout
        self.assertNotIn("| llama.cpp", text)
        self.assertIn("### In no speed table", text)
        self.assertIn("- `llama-gpu-0-recorded` (llama.cpp, GPU): failed, token 2 is 5, the reference has {}; "
                      "first difference at token 2".format(ANSWER[2]), text)
        self.assertIn("| SmallAIOS", text)

    def test_setup_with_one_wrong_answer_is_in_no_speed_table(self):
        result = self.host_result(tokens_at={"4": ANSWER[:5]})
        self.assertEqual([run["status"] for run in result["runs"]].count("ok"), 5)
        text = self.tables().stdout
        self.assertNotIn("| llama.cpp", text)
        self.assertIn("- `llama-gpu-0-recorded` (llama.cpp, GPU): failed, token 5 is {}, the reference has {}; "
                      "first difference at token 5".format(END, ANSWER[5]), text)
        self.assertNotIn("| System |", text, "a table without a row is not printed")

    def test_stopped_run_is_in_no_speed_table(self):
        result = self.host_result(at={"request": 4, "token_seconds": 2.0, "write": {
            str(self.root / "sys/class/hwmon/hwmon1/curr1_input"): "4900\n"}})
        self.assertEqual([run["status"] for run in result["runs"]], ["ok", "ok", "ok", "stopped"])
        text = self.tables().stdout
        self.assertNotIn("| llama.cpp", text)
        self.assertIn("stopped, input current 4.90 A, above 4.8 A", text)

    def test_host_with_client_times_only_is_at_least(self):
        self.host_result(timings="missing")
        row = next(line for line in self.tables().stdout.splitlines() if line.startswith("| llama.cpp"))
        cells = [cell.strip() for cell in row.split("|")]
        self.assertEqual(cells[3], "none: the host gave no times of its own")
        self.assertRegex(cells[5], r"^at least \d+\.\d\d \(")
        self.assertRegex(cells[6], r"^at least \d+\.\d\d \(")

    def test_rounding_and_left_out_runs_are_marked(self):
        top = [[{"id": token, "logit": 30.0}, {"id": 1, "logit": 10.0}] for token in ANSWER]
        top[3] = [{"id": ANSWER[3], "logit": 20.0}, {"id": 4242, "logit": 19.99}]
        self.reference(step_top_logits=top, rounding_margin=0.05)
        self.host_result(tokens=ANSWER[:3] + [4242] + ANSWER[4:-1], token_seconds=0.04, at={
            "request": 3, "write": {str(self.root / "sys/class/hwmon/hwmon2/oc1_event_cnt"): "1\n"}})
        row = next(line for line in self.tables().stdout.splitlines() if line.startswith("| llama.cpp"))
        self.assertIn("differs by rounding at token 3", row)
        self.assertIn("1 left out: throttled: oc1_event_cnt rose", row)
        self.assertIn("fewer than 5 runs", row)

    def test_result_made_with_made_up_files_is_refused(self):
        self.run_setup(code=0)
        (self.out / (self.setup + ".host.log")).unlink()
        self.assert_refused(self.tables(), "made with made-up system files")
        done = self.tables("--simulated")
        self.assertEqual(done.returncode, 0)
        self.assertIn("SIMULATED", done.stdout)

    def test_result_that_tells_who_or_where_is_refused(self):
        self.serial("smallaios-cpu-recorded", self.log())
        path = self.out / "smallaios-cpu-recorded.json"
        clean = json.loads(path.read_text())
        self.assertEqual(self.tables().returncode, 0)
        for key, value, what in (
                ("version", socket.gethostname().split(".")[0], "this machine's host name"),
                ("version", "built by tester42", "this machine's user name"),
                ("version", SOMEBODYS_HOME + "/SmallAIOS", "a home path"),
                ("version", "/Users/somebody/SmallAIOS", "a home path"),
                ("version", "/root/SmallAIOS", "root's home path"),
                ("version", SOMEBODYS_MAIL, "an e-mail address"),
                ("version", "48:b0:2d:00:11:22", "a hardware address"),
                # Addresses that RFC 5737 keeps for examples: nobody has them.
                ("version", "built on 192.0.2.1", "a network address"),
                ("version", "198.51.100.7:8080", "a network address"),
                ("hostname", "x", "a field for a name or number"),
                ("serial_number", "1423", "a field for a name or number")):
            if len(value) < 3 and key == "version":
                continue
            with self.subTest(what=what, value=value):
                path.write_text(json.dumps(dict(clean, **{key: value})))
                self.assert_refused(self.tables(), "no tables are made", what)
        # The address the host listens on, and numbers with dots that are none.
        for value in ("127.0.0.1", "0.0.0.0", "36.4.7", "b8708, CUDA 12.6", "1.2.3.4.5"):
            with self.subTest(value=value):
                path.write_text(json.dumps(dict(clean, version=value)))
                self.assertEqual(self.tables().returncode, 0)
        path.write_text(json.dumps(clean))
        self.assertEqual(self.tables().returncode, 0)

    def test_run_and_serial_write_no_result_that_tells_who(self):
        self.assert_refused(self.serial("smallaios-cpu-recorded", self.log(), more=("--version", SOMEBODYS_HOME + "/x")),
                            "the result would hold a home path", "nothing was written")
        self.assertFalse(self.out.exists())
        self.settings(version="27.5.1, built by tester42")
        self.assert_refused(self.run_setup(), "the result would hold this machine's user name")
        self.assertEqual(self.started(), [])

    def row(self, system, **clocks):
        return {"result": {"system": system}, "clocks": clocks}

    def test_equal_clocks_needs_all_three_rates_within_5_percent(self):
        ours = self.row("SmallAIOS", gpu_mhz=[306.0], memory_mhz=[665.6], cpu_mhz=[1497.6])
        near = self.row("llama.cpp", gpu_mhz=[306.0], memory_mhz=[680.0], cpu_mhz=[1497.6, 1459.2])
        self.assertEqual(llm_hosts.equal_clocks([ours, near]), (True, []))
        far = self.row("llama.cpp", gpu_mhz=[306.0], memory_mhz=[2133], cpu_mhz=[1497.6])
        equal, differences = llm_hosts.equal_clocks([ours, far])
        self.assertFalse(equal)
        self.assertEqual(differences, ["memory: SmallAIOS 665.6 MHz, Linux 2133 MHz"])
        edge = self.row("llama.cpp", gpu_mhz=[322.0], memory_mhz=[665.6], cpu_mhz=[1497.6])  # 5.2 % above
        self.assertFalse(llm_hosts.equal_clocks([ours, edge])[0])
        moved = self.row("SmallAIOS", gpu_mhz=[306.0], memory_mhz=[204.0, 665.6], cpu_mhz=[1497.6])
        self.assertFalse(llm_hosts.equal_clocks([moved, near])[0], "a rate that moved is not one rate")
        unknown = self.row("SmallAIOS", gpu_mhz=[306.0], memory_mhz="not measured", cpu_mhz=[1497.6])
        self.assertEqual(llm_hosts.equal_clocks([unknown, near]),
                         (False, ["memory rate not measured on the bare board"]))
        # One row without a rate does not hide what the other rows show.
        one = {"result": {"system": "SmallAIOS", "path": "CPU, 1 core"},
               "clocks": {"gpu_mhz": "not measured", "memory_mhz": "not measured", "cpu_mhz": "not measured"}}
        host = self.row("llama.cpp", gpu_mhz=[612.0], memory_mhz=[2133.0], cpu_mhz=[1420.8])
        self.assertEqual(llm_hosts.equal_clocks([one, moved, host]), (False, [
            "GPU rate not measured on the bare board (CPU, 1 core)",
            "GPU: SmallAIOS 306 MHz, Linux 612 MHz",
            "memory rate not measured on the bare board (CPU, 1 core)",
            "memory: SmallAIOS 204 to 665.6 MHz, Linux 2133 MHz",
            "CPU rate not measured on the bare board (CPU, 1 core)",
            "CPU: SmallAIOS 1497.6 MHz, Linux 1420.8 MHz"]))

    def test_table_at_setting_b_is_named_by_the_5_percent_rule(self):
        self.mode("25W")
        self.fresh_logger()
        del self.config["settings"]["B"]["missing"]
        self.save_config()
        rates = "[llm]  CPU rate: 1190.4 MHz\n[llm]  Memory rate: 2133 MHz\n[llm]  GPU rate: 306 MHz\n"
        self.serial("smallaios-gpu-recorded", self.log(more=rates))
        self.host_result("llama-gpu-B-recorded")
        text = self.tables().stdout
        self.assertIn("### Recorded question, BF16, Linux near SmallAIOS's clocks", text)
        self.assertIn("At equal clocks: the GPU, memory and CPU rates of both sides lie within 5 %", text)
        self.serial("smallaios-gpu-recorded", self.log(more=rates.replace("2133", "665.6")))
        (self.out / "smallaios-gpu-recorded.json").unlink()
        self.serial("smallaios-gpu-recorded", self.log(more=rates.replace("2133", "665.6")))
        text = self.tables().stdout
        self.assertIn("Near SmallAIOS's clocks, not at equal clocks: memory: SmallAIOS 665.6 MHz, "
                      "Linux 2133 MHz. No conclusion about the software alone.", text)
        self.assertNotIn("At equal clocks", text)

    def test_table_at_setting_a_says_what_the_mode_limits(self):
        self.mode("25W")
        self.serial("smallaios-gpu-recorded", self.log())
        self.host_result("llama-gpu-A-recorded")
        text = self.tables().stdout
        self.assertIn("The 25 W mode limits the GPU to 408 MHz of 918 MHz; a host would probably be faster in the "
                      "standard MAXN mode, which was not run.", text)
        self.assertIn("Not at equal clocks: memory rate not measured on Linux (GPU); CPU rate not measured on the "
                      "bare board (GPU for the weight matrices, 1 core for the rest).", text)

    def test_help_describes_the_result_format(self):
        with contextlib.redirect_stdout(io.StringIO()) as output, self.assertRaises(SystemExit):
            llm_hosts.main(["--help"])
        for word in ("Result file, one per setup", "first_difference", "engine", "client", "simulated",
                     "answer_rate is the answer tokens after the first", "When no host starts"):
            self.assertIn(word, output.getvalue())

    def test_real_config_is_whole(self):
        config = llm_hosts.load_config(REPO / "bench/configs/llm-hosts.json")
        for name, setup in config["setups"].items():
            with self.subTest(setup=name):
                self.assertIn(setup["question"], config["questions"])
                self.assertIn(setup["model"], config["models"])
                if not setup.get("serial"):
                    host = config["hosts"][setup["host"]]
                    self.assertRegex(host["image"], r"^ghcr\.io/nvidia-ai-iot/\w+@sha256:[0-9a-f]{64}$")
                    self.assertTrue(set(config["settings"][setup["setting"]]["modes"]) <= {"10W", "15W", "25W"})
                    command, _ = llm_hosts.host_command(config, name, 8)
                    self.assertEqual(command[command.index("--host") + 1], "127.0.0.1")
        done = subprocess.run([sys.executable, str(SCRIPT), "setups"], capture_output=True, text=True, check=False)
        self.assertEqual(done.returncode, 0)
        self.assertIn("llama-gpu-0-recorded             ready", done.stdout)


class ReviewCheckTests(Sandbox):
    """Found in review: ways past `check` that the first tests did not close."""

    def test_sensor_that_reads_zero_or_less_is_no_reading(self):
        for name, text in (("in1_input", "0\n"), ("curr1_input", "0\n"), ("curr1_input", "-40\n")):
            with self.subTest(file=name, text=text.strip()):
                self.board("15W")
                self.put("/sys/class/hwmon/hwmon1/" + name, text)
                self.assert_no_host("input current or voltage (VDD_IN) cannot be read")
        limits = llm_hosts.Limits(llm_hosts.limits({}))
        for milliamp, millivolt in ((0, 5000), (1200, 0), (-1, 5000)):
            seen = {"time": 0, "milliamp": milliamp, "millivolt": millivolt, "temperature_mc": 40000,
                    "milliwatt": milliamp * millivolt // 1000}
            self.assertIn("can no longer be read", limits.passed(seen) or "")

    def test_config_cannot_stretch_the_time_between_looks(self):
        for given, used in ((60, 1), (1, 1), (0.5, 0.5), (0, 1), (-3, 1), ("often", 1), (True, 1)):
            with self.subTest(given=given):
                self.assertEqual(llm_hosts.limits({"limits": {"look_seconds": given}})["look_seconds"], used)

    def test_system_file_named_with_a_way_up_is_refused(self):
        self.config["system_files"]["l4t_release"] = "/etc/../etc/nv_tegra_release"
        self.save_config()
        self.assert_refused(self.check("--record"), "..")
        self.assertFalse(self.out.exists())

    def test_file_beside_the_pinned_ones_starts_no_host(self):
        self.setup = "vllm-gpu-A-recorded"
        self.mode("25W")
        self.assert_host_allowed()
        # What the model page has besides, and what a download tool leaves, is no part of the model.
        for harmless in ("README.md", ".gitattributes", "model.sig",
                         ".cache/huggingface/download/config.json.metadata"):
            self.put(harmless, "x", root=self.models / "granite-4.0-350m")
        self.assert_host_allowed()
        extra = self.put("added_tokens.json", '{"<mine>": 100300}', root=self.models / "granite-4.0-350m")
        self.assert_no_host("granite-4.0-350m/added_tokens.json", "is not pinned")
        extra.unlink()
        self.put("onnx/model.safetensors", "x", root=self.models / "granite-4.0-350m")
        self.assert_no_host("granite-4.0-350m/onnx/model.safetensors", "is not pinned")

    def test_other_files_beside_a_single_model_file_are_left_alone(self):
        # The model directory may hold the other hosts' models: llama.cpp is given one file by name.
        self.put("something-else.gguf", "x", root=self.models)
        self.assert_host_allowed()

    def test_model_file_that_is_a_link_out_of_the_directory_starts_no_host(self):
        name = "granite-4.0-350m-bf16.gguf"
        elsewhere = self.box / "elsewhere.gguf"
        (self.models / name).rename(elsewhere)
        (self.models / name).symlink_to(elsewhere)
        self.assert_no_host("model file {} is a link that leaves the model directory".format(name))
        (self.models / name).unlink()
        (self.models / "real.gguf").write_bytes(elsewhere.read_bytes())
        (self.models / name).symlink_to("real.gguf")
        self.assert_host_allowed()

    def test_model_directory_with_a_colon_starts_no_host(self):
        other = self.box / "models:rw"
        shutil.copytree(self.models, other)
        self.models = other
        self.assert_no_host("--models", "':'")

    def test_made_up_board_is_never_given_to_the_real_runtime(self):
        (self.box / "bin").mkdir()
        (self.box / "bin/docker").symlink_to(HERE / "llm_hosts_fakes/runtime.py")
        env = dict(self.environment(), LLM_HOSTS_TEST_RUNTIME=str(self.box / "bin/docker"))
        for words in (("check", self.setup), ("run", self.setup)):
            done = subprocess.run(self.command(*words, *self.paths()), capture_output=True, text=True, check=False,
                                  env=env, cwd=self.box / "cwd", timeout=120)
            self.assertNotEqual(done.returncode, 0, done.stdout)
            self.assertIn("made-up system files are never used with a real container runtime", done.stderr)
        self.assertEqual(self.calls(), [])


class ReviewRunTests(Sandbox):
    """Found in review: what could go wrong while a host runs."""

    def stopped_at_request_3(self, path, text, reason):
        self.scenario(tokens=ANSWER[:-1], at={"request": 3, "token_seconds": 2.0,
                                              "write": {str(self.root / path.lstrip("/")): text}})
        begun = time.monotonic()
        self.run_setup(code=2)
        self.assertLess(time.monotonic() - begun, 8.0, "the host was not stopped at once")
        result = self.result()
        self.assertEqual(result["status"], "stopped")
        self.assertIn(reason, result["reason"])
        self.assertEqual([run["status"] for run in result["runs"]], ["ok", "ok", "stopped"])
        self.assertEqual([p for p in (self.state / "containers").iterdir() if p.suffix != ".log"], [])

    def test_power_mode_that_changes_during_a_run_stops_the_host(self):
        self.stopped_at_request_3("/var/lib/nvpmodel/status", "pmode:{:04d}\n".format(MODES.index("MAXN")),
                                  "the power mode changed from 15W to MAXN")

    def test_power_mode_that_can_no_longer_be_read_stops_the_host(self):
        self.stopped_at_request_3("/var/lib/nvpmodel/status", "\n", "the power mode changed from 15W to unknown")

    def test_sensor_that_reads_zero_stops_the_host(self):
        self.stopped_at_request_3("/sys/class/hwmon/hwmon1/curr1_input", "0\n", "can no longer be read")

    def monitor(self, stop):
        config = self.config
        return llm_hosts.Monitor(llm_hosts.Board(), config, None, llm_hosts.limits(config), 0.01, stop)

    def test_monitor_that_breaks_stops_the_host_and_says_so(self):
        stops = []
        monitor = self.monitor(lambda: stops.append(1) or True)
        monitor.armed = True
        real, llm_hosts.look = llm_hosts.look, lambda *_: {}["no such key"]
        self.addCleanup(setattr, llm_hosts, "look", real)
        with contextlib.redirect_stderr(io.StringIO()):
            monitor.start()
            monitor.join(timeout=5)
        self.assertFalse(monitor.is_alive())
        self.assertEqual(stops, [1])
        self.assertIn("the looks at power and heat failed (KeyError)", monitor.stopped_for or "")

    def test_host_that_is_not_gone_is_stopped_again_at_the_next_look(self):
        stops = []

        def stop():
            stops.append(1)
            return len(stops) >= 3

        monitor = self.monitor(stop)
        monitor.armed = True
        hot = {"time": 0, "milliamp": 5000, "millivolt": 5000, "milliwatt": 25000, "temperature_mc": 40000}
        real, llm_hosts.look = llm_hosts.look, lambda *_: dict(hot, time=time.monotonic())
        self.addCleanup(setattr, llm_hosts, "look", real)
        monitor.start()
        time.sleep(0.5)
        monitor.done.set()
        monitor.join(timeout=5)
        self.assertEqual(len(stops), 3, "stopped again until the host was gone, and then no more")
        self.assertIn("input current 5.00 A", monitor.stopped_for)

    def interrupt(self, times):
        self.scenario(tokens=ANSWER[:-1], token_seconds=1.0)
        self.settings(stop_seconds=1.5)
        script = subprocess.Popen(self.command("run", self.setup, *self.paths()), env=self.environment(),
                                  cwd=self.box / "cwd", stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        self.addCleanup(script.kill)
        deadline = time.monotonic() + 20
        while not (self.state / "requests.jsonl").exists() and time.monotonic() < deadline:
            time.sleep(0.05)
        script.send_signal(signal.SIGTERM)
        for _ in range(times - 1):
            while not any(call[0] == "stop" for call in self.calls()) and time.monotonic() < deadline:
                time.sleep(0.05)
            time.sleep(0.2)
            script.send_signal(signal.SIGINT)
        _, errors = script.communicate(timeout=30)
        return script.returncode, errors

    def test_second_interrupt_while_the_host_is_being_stopped_changes_nothing(self):
        code, errors = self.interrupt(times=2)
        self.assertEqual(code, 2, errors)
        self.assertNotIn("Traceback", errors)
        self.assertEqual([p for p in (self.state / "containers").iterdir() if p.suffix != ".log"], [])
        result = self.result()
        self.assertIn("interrupted", result["reason"])
        self.assertTrue(result["host_removed"])

    def test_runtime_is_out_of_reach_of_the_terminals_interrupt(self):
        # Ctrl-C goes to every program of the terminal's session at once. A
        # `stop` that died of it would leave the host running.
        self.run_setup(code=0)
        sessions = [json.loads(line) for line in (self.state / "sessions.jsonl").read_text().splitlines()]
        self.assertIn("stop", [verb for verb, _ in sessions])
        self.assertEqual([verb for verb, same in sessions if same], [])

    def test_files_are_not_written_through_links(self):
        self.out.mkdir()
        outside = self.box / "outside"
        outside.mkdir()
        for name in (self.setup + ".host.log", self.setup + ".json.part"):
            (self.out / name).symlink_to(outside / name)
        self.run_setup(code=0)
        self.assertEqual(list(outside.iterdir()), [])
        self.assertEqual(self.result()["status"], "ok")
        self.assertFalse((self.out / (self.setup + ".host.log")).is_symlink())

    def test_user_whose_name_is_a_word_of_the_config_can_still_measure(self):
        # "nvidia" is a usual user name on a Jetson, and part of every image's name.
        self.user = "nvidia"
        self.run_setup(code=0)
        self.assertEqual(self.result()["status"], "ok")
        # A name that the public files do not hold is still found.
        self.user = "tester42"
        (self.out / (self.setup + ".json")).unlink()
        self.settings(version="27.5.1, built by tester42")
        self.assert_refused(self.run_setup(), "the result would hold this machine's user name")


class ReviewTableTests(Sandbox):
    """Found in review: what a table must not keep quiet."""

    host_result = SerialAndTableTests.host_result
    tables = SerialAndTableTests.tables

    def test_board_that_was_not_as_the_setting_says_is_marked(self):
        self.mode("25W")
        self.host_result("llama-gpu-A-recorded")
        text = self.tables().stdout
        self.assertIn("the board was not as setting A says: cpus_online is 4, the setting expects 8, "
                      "gpu_hz_max is 612000000, the setting expects 408000000, "
                      "gpu_units is 2, the setting expects 4", text)
        self.assertIn("The 25 W mode limits the GPU to 408 MHz of 918 MHz", text)
        self.assertIn("That did not hold for every row: see the marks.", text)


if __name__ == "__main__":
    unittest.main()
