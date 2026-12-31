#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Build SmallAIOS's own GPU kernels: Rust to PTX to an image, and a manifest
(OpenSpec orin-ga10b-compute-v1, design decision 13).

Usage:
  build_gpu_kernels.py [--gpu sm_87|sm_86] [--out DIR] [--ptxas FILE]
                       [--source DIR] [--ptx-only]

  --gpu       sm_87 is the Orin (default), sm_86 a PC's GPU for the tests
  --out       default build/gpu-kernels, which git ignores
  --ptxas     NVIDIA's assembler, default /usr/local/cuda-12.6/bin/ptxas
  --source    default gpu-kernels
  --ptx-only  compile and check the PTX, without ptxas, image and manifest

Every build is clean, in a directory of its own. Another version of either tool
is refused. So is PTX that holds anything this script does not know, a call, or
barriers that break the rules in gpu-kernels/src/gpu.rs.

Never commit or pass on an image: NVIDIA's licence does not clearly allow it.
"""

import argparse
import hashlib
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RUSTC = "rustc 1.95.0-nightly (905b92696 2026-01-31)"
PTXAS = "Cuda compilation tools, release 12.6, V12.6.85"
TARGET = "nvptx64-nvidia-cuda"
# The language version the pinned compiler writes for each GPU.
GPUS = {"sm_87": "7.4", "sm_86": "7.1"}
# Without its own fused multiply-add for `a * b + c`, so that results equal the
# CPU's bit by bit. The kernel sets up no stack for a GPU program: anything that
# needs one is refused.
PTXAS_OPTIONS = ("--opt-level=3", "--fmad=false", "--warn-on-local-memory-usage",
                 "--warn-on-spills", "--warning-as-error")


class Refused(Exception):
    """The build ends here, with this reason."""


# ---- The check of the PTX ----

DECLARATION = re.compile(r"^// smallaios-kernel (\w+) barriers=(\d+)$", re.M)
COMMENT = re.compile(r'"[^"\n]*"|//[^\n]*|/\*.*?\*/', re.S)
LABEL = re.compile(r"([$\w]+):(?!:)\s*")
INSTRUCTION = re.compile(r"(@!?[%$\w]+\s+)?([a-z]\w*)((?:\.\w+)*)\s*(.*)", re.S)


def check_ptx(text, gpu):
    """Returns {kernel: barriers}. Refuses what it does not know."""
    declared = {}
    for name, barriers in DECLARATION.findall(text):
        if name in declared:
            raise Refused(f"kernel {name} is declared twice")
        declared[name] = int(barriers)
    # Strings may hold what looks like code. None of them matters here.
    text = COMMENT.sub(lambda m: '""' if m[0][0] == '"' else " ", text)

    header = re.match(r"\s*\.version (\S+)\s+\.target (\S+)\s*\n\s*\.address_size 64\s", text)
    if not header or (header[1], header[2]) != (GPUS[gpu], gpu):
        raise Refused(f"the PTX is not version {GPUS[gpu]} for {gpu}")
    at, bodies = header.end(), {}
    while text[at:].strip():
        rest = text[at:].lstrip()
        at = len(text) - len(rest)
        shared = re.match(r"\.shared [^;(){}]*;", rest)
        entry = re.match(r"\.visible \.entry (\w+)\s*\([^()]*\)\s*\{", rest)
        if shared:
            at += shared.end()
        elif entry:
            if entry[1] in bodies:
                raise Refused(f"kernel {entry[1]} is there twice")
            start = at + entry.end()
            at = closing_brace(text, start, entry[1]) + 1
            bodies[entry[1]] = text[start : at - 1]
        else:
            what = " ".join(rest.split())[:120]
            hint = " Did a kernel call something, such as a panic?" if ".func" in what else ""
            raise Refused(f"the PTX holds more than kernels and shared memory: {what}.{hint}")
    if set(bodies) != set(declared):
        odd = ", ".join(sorted(set(bodies) ^ set(declared)))
        raise Refused(f"declared and compiled kernels differ: {odd or 'none'}")
    if not bodies:
        raise Refused("the PTX holds no kernel")
    for name, body in bodies.items():
        check_kernel(name, body, declared[name])
    return dict(sorted(declared.items()))


def closing_brace(text, start, name):
    depth = 1
    for at in range(start, len(text)):
        depth += {"{": 1, "}": -1}.get(text[at], 0)
        if depth == 0:
            return at
    raise Refused(f"kernel {name} has no end")


def check_kernel(name, body, declared):
    """Number of barriers, and that every way through the kernel passes each of
    them exactly once."""

    def refuse(why):
        raise Refused(f"kernel {name}: {why}")

    ways, labels, barriers, ends = [], {}, [], []  # `ways`: where each instruction leads
    for statement in body.split(";"):
        # Braces around a statement only limit names in inline assembly.
        statement = statement.lstrip("{} \t\n")
        while label := LABEL.match(statement):
            if label[1] in labels:
                refuse(f"label {label[1]} is there twice")
            labels[label[1]] = len(ways)
            statement = statement[label.end() :].lstrip("{} \t\n")
        if not statement.strip() or re.match(r"\.(reg|pragma)\s", statement):
            continue
        instruction = INSTRUCTION.fullmatch(statement.strip())
        if not instruction:
            refuse(f"unknown statement: {' '.join(statement.split())[:120]}")
        condition, operation, modifiers, operands = instruction.groups()
        here = len(ways)
        onward = [here + 1]
        if operation in ("call", "brx", "jmp", "jmpx"):
            refuse(f"holds a {operation}")
        elif operation == "bra":
            onward = [operands.strip()] + (onward if condition else [])
        elif operation in ("ret", "exit", "trap"):
            ends.append(here)
            onward = onward if condition else []
        elif operation in ("bar", "barrier"):
            if (condition, operation + modifiers, operands.split()) != (None, "bar.sync", ["0"]):
                refuse(f"unknown kind of barrier: {' '.join(statement.split())}")
            barriers.append(here)
        ways.append(onward)
    for onward in ways:
        for i, target in enumerate(onward):
            if isinstance(target, str):
                if target not in labels:
                    refuse(f"unknown branch target {target}")
                onward[i] = labels[target]
            if onward[i] >= len(ways):
                refuse("runs past its end")
    if not ways:
        refuse("is empty")

    if len(barriers) != declared:
        refuse(f"declares {declared} barriers, and the PTX holds {len(barriers)}")
    for barrier in barriers:
        if barrier in reached(ways, ways[barrier]):
            refuse("a barrier stands in a loop")
        if reached(ways, [0], without=barrier) & set(ends):
            refuse("a barrier stands under a condition")


def reached(ways, start, without=None):
    seen, todo = set(), list(start)
    while todo:
        at = todo.pop()
        if at not in seen and at != without:
            seen.add(at)
            todo += ways[at]
    return seen


# ---- The tools ----


def run(command, **options):
    try:
        done = subprocess.run([str(c) for c in command], stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT, text=True, check=False, **options)
    except OSError as error:
        raise Refused(f"cannot run {command[0]}: {error.strerror}") from error
    if done.returncode:
        raise Refused(f"{Path(command[0]).name} failed:\n{done.stdout.strip()}")
    return done.stdout


def rust_tools():
    """The directory of the pinned compiler itself, past rustup's switches."""
    # In the repository, where rust-toolchain.toml counts.
    found = run(["rustc", "--version"], cwd=ROOT).strip()
    if found != RUSTC:
        raise Refused(f"wrong Rust compiler: found '{found}', need '{RUSTC}'")
    return Path(run(["rustc", "--print", "sysroot"], cwd=ROOT).strip()) / "bin"


def check_ptxas(ptxas):
    lines = run([ptxas, "--version"]).splitlines()
    if PTXAS not in lines:
        found = next((line for line in lines if "release" in line), " ".join(lines)[:120])
        raise Refused(f"wrong ptxas: {ptxas} is '{found}', need '{PTXAS}'")


def compile_ptx(source, gpu, work):
    tools = rust_tools()
    # Nothing in the caller's environment may change the result.
    environment = {key: value for key, value in os.environ.items()
                   if key in ("CARGO_HOME", "RUSTUP_HOME") or not key.startswith(("CARGO", "RUST"))}
    environment["RUSTC"] = str(tools / "rustc")
    environment["CARGO_ENCODED_RUSTFLAGS"] = f"-Ctarget-cpu={gpu}"
    run([tools / "cargo", "rustc", "--release", "--locked", "-Zbuild-std=core", "--target", TARGET,
         "--target-dir", work / "target", "--", "--emit=asm", "-Dwarnings"],
        cwd=source, env=environment)
    found = list((work / "target" / TARGET / "release/deps").glob("smallaios_gpu_kernels-*.s"))
    if len(found) != 1:
        raise Refused(f"the compiler wrote {len(found)} PTX files, not 1")
    return found[0].read_text()


def assemble(ptx, gpu, ptxas, work):
    """Runs in `work` on a fixed name, so that no path gets into the image."""
    check_ptxas(ptxas)
    (work / "kernels.ptx").write_text(ptx)
    said = run([ptxas, f"--gpu-name={gpu}", *PTXAS_OPTIONS, "--output-file", "kernels.cubin",
                "kernels.ptx"], cwd=work)
    if said.strip():
        raise Refused(f"ptxas has something to say:\n{said.strip()}")
    return (work / "kernels.cubin").read_bytes()


def source_files(source):
    return [source / "Cargo.toml", source / "Cargo.lock", *sorted((source / "src").rglob("*.rs"))]


def build(gpu="sm_87", source=ROOT / "gpu-kernels", ptxas="/usr/local/cuda-12.6/bin/ptxas",
          ptx_only=False):
    """Returns (kernels, PTX, image, manifest). The last two may be None."""
    with tempfile.TemporaryDirectory(prefix="gpu-kernels-") as temporary:
        work = Path(temporary)
        if not ptx_only:
            check_ptxas(ptxas)
        # Compile a copy: what the manifest names is what was compiled.
        copy = work / "source"
        for file in source_files(source):
            (copy / file.relative_to(source)).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(file, copy / file.relative_to(source))
        manifest = [f"smallaios-gpu-kernels 1 {gpu}", f"tool {RUSTC}", f"tool ptxas: {PTXAS}",
                    f"rustc-options -Ctarget-cpu={gpu} -Zbuild-std=core --release",
                    f"ptxas-options {' '.join(PTXAS_OPTIONS)}"]
        for file in source_files(copy):
            manifest.append(f"source {summary(file.read_bytes())} {file.relative_to(copy)}")
        ptx = compile_ptx(copy, gpu, work)
        kernels = check_ptx(ptx, gpu)
        if ptx_only:
            return kernels, ptx, None, None
        image = assemble(ptx, gpu, ptxas, work)
    manifest.append(f"ptx {summary(ptx.encode())} kernels-{gpu}.ptx")
    manifest.append(f"image {summary(image)} kernels-{gpu}.cubin")
    manifest += [f"kernel {name} barriers={count}" for name, count in kernels.items()]
    return kernels, ptx, image, "\n".join(manifest) + "\n"


def summary(content):
    return f"{hashlib.sha256(content).hexdigest()} {len(content)}"


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--gpu", choices=GPUS, default="sm_87")
    parser.add_argument("--out", type=Path, default=ROOT / "build/gpu-kernels")
    parser.add_argument("--ptxas", type=Path, default=Path("/usr/local/cuda-12.6/bin/ptxas"))
    parser.add_argument("--source", type=Path, default=ROOT / "gpu-kernels")
    parser.add_argument("--ptx-only", action="store_true")
    options = parser.parse_args()
    try:
        # A refused build leaves no older image that could be taken for its own.
        files = [options.out / f"kernels-{options.gpu}.{end}" for end in ("ptx", "cubin", "manifest")]
        for file in files:
            file.unlink(missing_ok=True)
        kernels, *contents = build(options.gpu, options.source.resolve(),
                                   options.ptxas.absolute(), options.ptx_only)
        options.out.mkdir(parents=True, exist_ok=True)
        for file, content in zip(files, contents):
            if content is not None:
                file.write_bytes(content if isinstance(content, bytes) else content.encode())
                print(f"{summary(file.read_bytes())} {file}")
        print(f"PASS: {len(kernels)} kernels for {options.gpu}: {', '.join(kernels)}")
    except Refused as why:
        sys.exit(f"ERROR: {why}")


if __name__ == "__main__":
    main()
