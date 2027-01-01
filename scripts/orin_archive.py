#!/usr/bin/env python3
"""Make and check the release archive for the Jetson Orin NX.

OpenSpec release-v0-3-0-readiness-v1, design decision 11 and task 5.1.
Spec: release-process, "No third-party binaries without a clear right".
CI (`ci.yml`, job "Orin Archive") and the release workflow (`release.yml`)
both call this script; nothing else makes the archive.

    orin_archive.py build --version V [--out DIR] [--efi FILE] [--commit SHA]
        Build the kernel, write `smallaios-orin-nx-vV.zip` into DIR (default
        build/orin-archive, which git ignores) and check it. With --efi the
        kernel is not built: the given file is packed. The name of the
        archive and the build of its kernel are the `[[archive]]` entry of
        `ci/release-files.toml`.

    orin_archive.py check ARCHIVE
        Unpack the archive and fail, with the name of the file, if it holds
        anything but the files listed below, or NVIDIA's GPU firmware, a
        compiled GPU kernel or a model.

    orin_archive.py name --version V
        Print the file name of the archive.

What the archive holds, and nothing else:

    EFI/BOOT/BOOTAA64.EFI      the kernel, as UEFI looks for it on a stick
    README.txt                 safety rules, what is missing and where to get it
    LICENSE.txt                Apache-2.0, the licence of SmallAIOS
    LICENSES/Inter-OFL-1.1.txt the boot screen's lettering is drawn with Inter
    LICENSES/MIT-nvgpu.txt     register definitions derived from NVIDIA's nvgpu

The rules of the check:

  1. Only these files. Every other entry is named.
  2. `scripts/check-no-gpu-firmware.sh` is run on the unpacked files: the
     name and the SHA-256 of each firmware file of
     `scripts/orin-gpu-firmware.list`, and the first bytes of a compiled GPU
     kernel (an ELF file for machine 190) or its name (.cubin, .fatbin).
  3. A model: by its name (.safetensors, .onnx, .gguf and others), by the
     SHA-256 of the weights that `scripts/make-model-dir.py` fetches, or by
     its first bytes (safetensors, GGUF, ONNX).
  4. An archive inside the archive, because nothing looks into it.
  5. The start of a compiled GPU kernel or of a GGUF model anywhere inside a
     file, and a kernel larger than 16 MiB: something would be built into it.
  6. The kernel is a UEFI program for AArch64, and README.txt names its
     SHA-256.
  7. The three licence texts are, byte for byte, the files of the repository
     they are copied from, and README.txt is a text of 16 KiB at most. So
     nothing can be appended to them.
  8. The archive file is its five entries, the list of them and nothing
     else: no byte in front of the first entry, between the entries or
     behind the list, no comment and no extra field.

Not found by this check: a firmware file or a safetensors model that is
built into the kernel and is smaller than the limit of rule 5. Only the
checksums of the firmware are known here, not its bytes.

Exit status: 0 good, 1 the archive is refused, 2 the check could not run.
"""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import argparse
import hashlib
import importlib.util
import os
import pathlib
import re
import shlex
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import zipfile

sys.dont_write_bytecode = True  # no __pycache__ beside the scripts
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import release_files  # noqa: E402  (same folder)

ROOT = pathlib.Path(__file__).resolve().parent.parent
KERNEL = "EFI/BOOT/BOOTAA64.EFI"
README = "README.txt"
# Path in the archive -> file of the repository it is copied from.
COPIED = {
    "LICENSE.txt": "LICENSE",
    "LICENSES/Inter-OFL-1.1.txt": "assets/brand/Inter-LICENSE.txt",
    "LICENSES/MIT-nvgpu.txt": "LICENSES/MIT-nvgpu.txt",
}
CONTENTS = sorted([KERNEL, README, *COPIED])
KERNEL_LIMIT = 16 * 1024 * 1024
README_LIMIT = 16 * 1024
BUILD_STD = ["-Z", "build-std=core,compiler_builtins,alloc",
             "-Z", "build-std-features=compiler-builtins-mem"]
FIRMWARE_CHECK = "scripts/check-no-gpu-firmware.sh"
MODEL_SCRIPT = "scripts/make-model-dir.py"
GUIDE = "docs/jetson-orin-uefi-boot.md"
WARNING = "NEVER LEAVE A BOARD THAT RUNS THIS KERNEL ALONE"

MODEL_SUFFIXES = (
    ".safetensors", ".onnx", ".gguf", ".ggml", ".pt", ".pth", ".ckpt", ".h5",
    ".tflite", ".npz", ".npy", ".pb", ".mlmodel",
)
MODEL_NAMES = ("pytorch_model.bin", "tokenizer.json", "tokenizer.model")
# The header of an ELF file for machine 190 (CUDA), as in
# check-no-gpu-firmware.sh, but looked for at every place of a file.
GPU_IMAGE = re.compile(rb"\x7fELF[\x00-\xff]{14}\xbe\x00")
# The start of a GGUF model, versions 1 to 3, at any place but the first.
GGUF_INSIDE = re.compile(rb"GGUF[\x01-\x03]\x00\x00\x00")
INNER_ARCHIVES = (
    (b"PK\x03\x04", "a zip archive"), (b"PK\x05\x06", "a zip archive"),
    (b"\x1f\x8b", "a gzip file"), (b"\xfd7zXZ\x00", "an xz file"),
    (b"\x28\xb5\x2f\xfd", "a zstd file"), (b"BZh", "a bzip2 file"),
    (b"7z\xbc\xaf\x27\x1c", "a 7z archive"),
)


class ArchiveError(Exception):
    """The archive cannot be made, or the check cannot run."""


def archive_entry(root, list_path=release_files.DEFAULT_LIST):
    """The `[[archive]]` entry of the release list for the Orin NX."""
    try:
        release_list = release_files.load_list(pathlib.Path(root) / list_path)
    except release_files.ListError as error:
        raise ArchiveError(f"{list_path}: {error}") from error
    entries = [entry for entry in release_list["archives"] if entry["script"] == "scripts/orin_archive.py"]
    if len(entries) != 1:
        raise ArchiveError(f"{list_path} must have one [[archive]] entry made by "
                           f"scripts/orin_archive.py; it has {len(entries)}")
    return entries[0]


def archive_name(entry, version):
    if not release_files.VERSION.match(version):
        raise ArchiveError(f"not a version like 0.3.0 or 0.3.0-rc1: {version!r}")
    return entry["name"].format(version=version)


def cargo_build_arguments(entry):
    """The build of the kernel. Must stay the same as the recipe
    `build-kernel-uefi-gpu-llm` of the Justfile; a test compares them."""
    arguments = ["build", "--release", "--target", entry["target"], "-p", entry["package"],
                 "--bin", entry["bin"], "--no-default-features", "--features", entry["features"]]
    for setting in entry.get("config", []):
        arguments += ["--config", setting]
    return arguments + BUILD_STD


def run(command, cwd, env=None):
    print("+ " + " ".join(shlex.quote(part) for part in command), flush=True)
    result = subprocess.run(command, cwd=cwd, env=env, check=False)
    if result.returncode != 0:
        raise ArchiveError(f"{command[0]} ended with status {result.returncode}")


def only_own_crates(root, entry):
    """The archive carries no list of third-party crates, so the kernel must
    have none. Fails if Cargo links a crate that is not of this repository."""
    result = subprocess.run(
        # CI sets CARGO_TERM_COLOR=always, and colour codes would end up in the lines.
        ["cargo", "--color", "never", "tree", "--locked", "-p", entry["package"], "--target", entry["target"],
         "--no-default-features", "--features", entry["features"],
         "-e", "normal", "--prefix", "none", "--format", "{p}"],
        cwd=root, capture_output=True, text=True, check=False,
    )
    if result.returncode != 0:
        raise ArchiveError(f"cargo tree failed:\n{result.stderr.strip()}")
    lines = {line.strip().removesuffix(" (*)") for line in result.stdout.splitlines() if line.strip()}
    foreign = sorted(line for line in lines if not re.search(r" \((/|[A-Za-z]:)[^)]*\)$", line))
    if foreign:
        raise ArchiveError(
            "the kernel links crates from outside this repository, and the archive has no "
            f"licence for them: {', '.join(foreign)}. Add their licences to the archive first")
    print(f"orin-archive: the kernel links {len(lines)} crates, all of this repository")


def build_kernel(root, entry):
    only_own_crates(root, entry)
    env = dict(os.environ, RUSTFLAGS=entry["rustflags"])
    run(["cargo", *cargo_build_arguments(entry)], cwd=root, env=env)
    built = root / "target" / entry["target"] / "release" / f"{entry['bin']}.efi"
    if not built.is_file():
        raise ArchiveError(f"the build left no {built}")
    return built


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def commit_of(root):
    result = subprocess.run(["git", "-C", str(root), "rev-parse", "HEAD"],
                            capture_output=True, text=True, check=False)
    return result.stdout.strip() if result.returncode == 0 else ""


def commit_time(root):
    """Seconds since 1970 for the time stamps in the archive: SOURCE_DATE_EPOCH,
    or the time of the commit, so that the same commit gives the same archive."""
    text = os.environ.get("SOURCE_DATE_EPOCH", "")
    if not text:
        result = subprocess.run(["git", "-C", str(root), "log", "-1", "--format=%ct"],
                                capture_output=True, text=True, check=False)
        text = result.stdout.strip() if result.returncode == 0 else ""
    return int(text) if text.isdigit() else 315532800  # 1980-01-01, the first day a zip knows


def readme_text(version, commit, kernel_sum, kernel_size, repository):
    base = f"https://github.com/{repository}"
    at_tag = f"{base}/blob/v{version}"
    return f"""\
SmallAIOS v{version} for the Jetson Orin NX 16 GB

{WARNING},
AND DO NOT RUN IT BESIDE EQUIPMENT THAT MATTERS.

Safety rules
------------
- Stay with the board, within reach of the power plug, for as long as it
  runs. Check that the fan turns.
- Nothing recovers a kernel that hangs. There is no hardware watchdog. A
  hang before the fan starts leaves the board without cooling: cut the power.
- Tried on one board only: a Jetson Orin NX 16 GB with NVIDIA's firmware
  36.4.7 (L4T 36.4.7), on a Seeed J401 carrier. Other Orins and other
  firmware versions are not tried.
- This is a prototype. It is not for any use where a failure can harm
  people or property.
- Read the first section of the board guide before the first boot:
  {at_tag}/{GUIDE}

In this archive
---------------
EFI/BOOT/BOOTAA64.EFI
    The kernel. The board's UEFI starts it from a USB stick.
    {kernel_size} bytes, SHA-256:
    {kernel_sum}
    Built from commit {commit or "(not recorded)"}
    of {base}
README.txt
    This file.
LICENSE.txt
    Apache License 2.0, the licence of SmallAIOS.
LICENSES/
    Licences of what the kernel was made with, see below.

Not in this archive
-------------------
The release may not pass these on, or they are better fetched from their
source. You get each one yourself; the board guide tells how and names the
scripts, which are in the source of SmallAIOS at the tag v{version}.

- The model, IBM Granite 4.0 350M (Apache-2.0, about 0.7 GB).
  `scripts/make-model-dir.py` fetches it from its publisher and checks it.
  Without the folder `model` on the stick the kernel only boots.
- NVIDIA's GPU firmware. `scripts/orin-gpu-firmware.sh` copies it from your
  own L4T 36.4.7 under NVIDIA's licence to you. The kernel holds the
  checksums of these files, not the files, and refuses any other file.
- The compiled GPU kernels. `scripts/build_gpu_kernels.py` builds them from
  the source of SmallAIOS with NVIDIA's compiler tools on your PC.

Without the file `gpu\\step.txt` on the stick the kernel never touches the
GPU. Start that way.

How to start
------------
1. Check the download in the folder that holds it, with the file SHA256SUMS
   of the release page:
       sha256sum --check --ignore-missing SHA256SUMS
   On Windows: `certutil -hashfile smallaios-orin-nx-v{version}.zip SHA256`
   and compare the result with the line in SHA256SUMS.
2. Copy the folder EFI to the top of a USB stick formatted as FAT32, so
   that the stick has \\EFI\\BOOT\\BOOTAA64.EFI.
3. Connect the serial console (115200 baud, 8N1), put the stick into the
   board and switch it on. Every further step is in the board guide.

Licences
--------
- SmallAIOS: Apache License 2.0, LICENSE.txt. The source is at
  {base}/tree/v{version}
- The kernel holds no third-party Rust crate. It holds the Rust toolchain's
  libraries `core`, `alloc` and `compiler_builtins` (MIT OR Apache-2.0;
  `compiler_builtins` also Apache-2.0 with LLVM exception), used here under
  the Apache License 2.0.
- The name on the boot screen is drawn with the Inter typeface:
  SIL Open Font License 1.1, LICENSES/Inter-OFL-1.1.txt.
- Register definitions for the GPU are derived from the source of NVIDIA's
  `nvgpu` driver: MIT, LICENSES/MIT-nvgpu.txt.
- The files are not signed. SHA256SUMS finds a damaged download; it does
  not prove who made the files.
"""


def write_archive(root, entry, version, kernel, out_dir, commit, repository):
    name = archive_name(entry, version)
    data = pathlib.Path(kernel).read_bytes()
    files = {KERNEL: data}
    readme = readme_text(version, commit, sha256(data), len(data), repository)
    # Windows' older editors need CR LF.
    files[README] = readme.replace("\n", "\r\n").encode("utf-8")
    for inside, source in COPIED.items():
        files[inside] = (root / source).read_bytes()
    stamp = time.gmtime(commit_time(root))[:6]
    out_dir.mkdir(parents=True, exist_ok=True)
    target = out_dir / name
    with zipfile.ZipFile(target, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
        for inside in sorted(files):
            info = zipfile.ZipInfo(inside, date_time=stamp)
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            archive.writestr(info, files[inside])
    return target


# ── The check ───────────────────────────────────────────────────────────


def model_checksums(root):
    """SHA-256 of every weights file that make-model-dir.py can fetch."""
    path = root / MODEL_SCRIPT
    spec = importlib.util.spec_from_file_location("make_model_dir", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    sums = {}
    for repository, _revision, files in module.MODELS.values():
        for name, (checksum, _size) in files.items():
            if len(checksum) == 64:
                sums[checksum] = f"{repository}/{name}"
    if not sums:
        raise ArchiveError(f"{MODEL_SCRIPT} names no weights")
    return sums


def looks_like_model(data):
    """What kind of model the first bytes show, or None."""
    if data[:4] == b"GGUF":
        return "a GGUF model"
    if len(data) > 10:
        (length,) = struct.unpack_from("<Q", data, 0)
        if 2 <= length <= len(data) - 8 and data[8:9] == b"{" and b'"' in data[9:12]:
            return "a safetensors file"
        # An ONNX model: field 1 (ir_version) as a small number, then field 2
        # (producer_name) or field 8 (opset_import) or field 7 (graph).
        if data[0] == 0x08 and data[1] < 0x40 and data[2] in (0x12, 0x3A, 0x42):
            return "an ONNX model"
    return None


def problems_of_entries(archive):
    """Rule 1 and what a zip must not do. Returns (problems, names that can be unpacked)."""
    problems = []
    names = []
    for info in archive.infolist():
        name = info.filename
        if info.is_dir():
            continue
        kind = (info.external_attr >> 16) & 0o170000
        if name.startswith("/") or ".." in pathlib.PurePosixPath(name).parts or "\\" in name:
            problems.append(f"{name!r} has a path that leaves the archive")
            continue
        if kind == 0o120000:
            problems.append(f"{name!r} is a link")
            continue
        if info.flag_bits & 0x1:
            problems.append(f"{name!r} is encrypted")
            continue
        if names.count(name):
            problems.append(f"{name!r} is in the archive twice")
            continue
        names.append(name)
    for name in names:
        if name not in CONTENTS:
            problems.append(f"{name!r} does not belong into the archive")
    for name in CONTENTS:
        if name not in names:
            problems.append(f"{name!r} is missing")
    return problems, names


def firmware_problems(root, folder, firmware_check):
    """Rule 2: the repository's own script, on the unpacked files."""
    script = pathlib.Path(firmware_check)
    if not script.is_absolute():
        script = root / script
    if not script.is_file():
        raise ArchiveError(f"{script} is missing")
    env = {key: value for key, value in os.environ.items()
           if key not in ("GIT_DIR", "GIT_INDEX_FILE", "GIT_WORK_TREE")}
    for command in (["git", "init", "-q", "."], ["git", "add", "-A", "-f", "."]):
        done = subprocess.run(command, cwd=folder, env=env, capture_output=True, text=True, check=False)
        if done.returncode != 0:
            raise ArchiveError(f"{' '.join(command)} failed: {done.stderr.strip()}")
    result = subprocess.run(["bash", str(script), str(folder)], env=env,
                            capture_output=True, text=True, check=False)
    lines = (result.stdout + result.stderr).splitlines()
    if result.returncode == 0:
        if not any(line.startswith("PASS: no GPU firmware") for line in lines):
            raise ArchiveError(f"{script.name} ended with 0 but did not say PASS")
        return [], next(line for line in lines if line.startswith("PASS"))
    found = [line.removeprefix("FAIL: ") for line in lines if line.startswith("FAIL: ")]
    if result.returncode != 1 or not found:
        raise ArchiveError(f"{script.name} could not run: {' '.join(lines)}")
    return found, ""


def layout_problems(path, archive):
    """Rule 8: every byte of the archive file belongs to an entry or to the
    list of entries. Bytes elsewhere are unpacked by no tool and so are seen
    by no other rule."""
    raw = pathlib.Path(path).read_bytes()
    problems = []
    if raw[:4] != b"PK\x03\x04":
        problems.append("there are bytes in front of the first entry of the archive")
    if archive.comment:
        problems.append(f"the archive has a comment of {len(archive.comment)} bytes")
    position = 0
    for info in sorted(archive.infolist(), key=lambda entry: entry.header_offset):
        name = info.filename
        if info.comment or info.extra:
            problems.append(f"{name!r} has a comment or an extra field")
        if info.flag_bits & 0x8:
            problems.append(f"{name!r} is written in a way this check does not read "
                            "(its sizes follow its data)")
            return problems
        start = info.header_offset
        if start > position:
            problems.append(f"there are {start - position} bytes in front of the entry {name!r} "
                            "that belong to no entry")
        elif start < position:
            problems.append(f"the entry {name!r} lies over the entry in front of it")
        if raw[start:start + 4] != b"PK\x03\x04" or start + 30 > len(raw):
            problems.append(f"the entry {name!r} does not start where the archive says")
            return problems
        name_length, extra_length = struct.unpack_from("<HH", raw, start + 26)
        if extra_length:
            problems.append(f"{name!r} has a comment or an extra field")
        position = start + 30 + name_length + extra_length + info.compress_size
    # The list of entries, then the 22 bytes that end a zip without a comment.
    end = raw[-22:]
    if len(raw) < 22 or end[:4] != b"PK\x05\x06":
        problems.append("there are bytes behind the end of the archive")
        return list(dict.fromkeys(problems))
    list_size, list_start = struct.unpack_from("<II", end, 12)
    if list_start > position:
        problems.append(f"there are {list_start - position} bytes between the last entry and "
                        "the list of entries that belong to no entry")
    elif list_start < position:
        problems.append("the list of entries does not start where the archive says")
    if list_start + list_size + 22 != len(raw):
        problems.append("there are bytes between the list of entries and the end of the archive")
    if GPU_IMAGE.search(raw):
        problems.append("the archive file holds a compiled GPU kernel outside its entries")
    if GGUF_INSIDE.search(raw):
        problems.append("the archive file holds a GGUF model outside its entries")
    return list(dict.fromkeys(problems))


def copied_problems(root, folder, names):
    """Rule 7: nothing is appended to a text, and no text is replaced."""
    problems = []
    for inside, source in COPIED.items():
        if inside in names and (folder / inside).read_bytes() != (root / source).read_bytes():
            problems.append(f"{inside!r} is not the file {source} of the repository")
    if README in names:
        data = (folder / README).read_bytes()
        if len(data) > README_LIMIT:
            problems.append(f"{README!r} has {len(data)} bytes, more than {README_LIMIT}: "
                            "something is appended to it")
        if b"\0" in data:
            problems.append(f"{README!r} is not a text: it holds a zero byte")
        try:
            data.decode("utf-8")
        except UnicodeDecodeError:
            problems.append(f"{README!r} is not a text: it is not UTF-8")
    return problems


def content_problems(root, folder, names, weights):
    """Rules 3 to 7."""
    problems = copied_problems(root, folder, names)
    for name in names:
        data = (folder / name).read_bytes()
        lower = pathlib.PurePosixPath(name).name.lower()
        if lower.endswith(MODEL_SUFFIXES) or lower in MODEL_NAMES:
            problems.append(f"{name!r} has the name of a model file")
        digest = sha256(data)
        if digest in weights:
            problems.append(f"{name!r} is the model file {weights[digest]}")
        kind = looks_like_model(data)
        if kind:
            problems.append(f"{name!r} is {kind}")
        for magic, what in INNER_ARCHIVES:
            if data.startswith(magic):
                problems.append(f"{name!r} is {what}: nothing looks into an archive inside the archive")
        if len(data) > 262 and data[257:262] == b"ustar":
            problems.append(f"{name!r} is a tar archive: nothing looks into an archive inside the archive")
        if GPU_IMAGE.search(data):
            problems.append(f"{name!r} holds a compiled GPU kernel")
        if GGUF_INSIDE.search(data, 1):
            problems.append(f"{name!r} holds a GGUF model")
    if KERNEL in names:
        problems.extend(kernel_problems(folder, names))
    return problems


def kernel_problems(folder, names):
    problems = []
    data = (folder / KERNEL).read_bytes()
    if len(data) > KERNEL_LIMIT:
        problems.append(f"{KERNEL!r} has {len(data)} bytes, more than {KERNEL_LIMIT}: "
                        "something is built into the kernel")
    good = False
    if data[:2] == b"MZ" and len(data) > 0x40:
        (header,) = struct.unpack_from("<I", data, 0x3C)
        if header + 24 + 70 <= len(data) and data[header:header + 4] == b"PE\0\0":
            machine, = struct.unpack_from("<H", data, header + 4)
            magic, = struct.unpack_from("<H", data, header + 24)
            subsystem, = struct.unpack_from("<H", data, header + 24 + 68)
            good = machine == 0xAA64 and magic == 0x20B and subsystem == 10
    if not good:
        problems.append(f"{KERNEL!r} is not a UEFI program for AArch64")
    if README in names:
        text = (folder / README).read_text(encoding="utf-8", errors="replace")
        if sha256(data) not in text:
            problems.append(f"{README!r} does not name the SHA-256 of the kernel in this archive")
        if WARNING not in "\n".join(text.splitlines()[:4]):
            problems.append(f"{README!r} does not start with the warning about a board left alone")
    return problems


def check_archive(root, path, firmware_check=FIRMWARE_CHECK):
    """Return (problems, facts). Raises ArchiveError if the check cannot run."""
    path = pathlib.Path(path)
    if not path.is_file():
        raise ArchiveError(f"no such file: {path}")
    if not zipfile.is_zipfile(path):
        return [f"{path.name} is not a zip archive"], []
    weights = model_checksums(root)
    with zipfile.ZipFile(path) as archive, \
            tempfile.TemporaryDirectory(prefix="orin-archive-check-") as temporary:
        bad = archive.testzip()
        if bad:
            return [f"{bad!r} is damaged in the archive"], []
        problems, names = problems_of_entries(archive)
        problems += layout_problems(path, archive)
        folder = pathlib.Path(temporary)
        total = 0
        for name in names:
            total += archive.getinfo(name).file_size
            if total > 4 * 1024 ** 3:
                raise ArchiveError("the archive unpacks to more than 4 GiB")
            target = folder / name
            target.parent.mkdir(parents=True, exist_ok=True)
            with archive.open(name) as source, open(target, "wb") as sink:
                shutil.copyfileobj(source, sink)
        if not names:
            return problems + ["the archive holds no file"], []
        problems += content_problems(root, folder, names, weights)
        found, passed = firmware_problems(root, folder, firmware_check)
        problems += found
        # A file found by two rules is named by each, but no line twice.
        problems = list(dict.fromkeys(problems))
        facts = [f"{name}: {(folder / name).stat().st_size} bytes, "
                 f"sha256 {sha256((folder / name).read_bytes())}" for name in sorted(names)]
        if passed:
            facts.append(f"{pathlib.Path(firmware_check).name}: {passed}")
    return problems, facts


def report(root, path, firmware_check):
    problems, facts = check_archive(root, path, firmware_check)
    for fact in facts:
        print(f"orin-archive: {fact}")
    if problems:
        print(f"orin-archive: {pathlib.Path(path).name} is refused, {len(problems)} problem(s):")
        for problem in problems:
            print(f"  FAIL: {problem}")
        print("None of this may be passed on with a release.")
        return 1
    print(f"orin-archive: PASS: {pathlib.Path(path).name} holds its {len(CONTENTS)} files and no "
          "GPU firmware, compiled GPU kernel or model")
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--root", default=str(ROOT), help="the repository")
    parser.add_argument("--list", default=release_files.DEFAULT_LIST)
    parser.add_argument("--firmware-check", default=FIRMWARE_CHECK,
                        help="the script of rule 2 (for this script's own tests)")
    commands = parser.add_subparsers(dest="command", required=True)
    build = commands.add_parser("build")
    build.add_argument("--version", required=True)
    build.add_argument("--out", default="build/orin-archive")
    build.add_argument("--efi", help="pack this kernel instead of building one")
    build.add_argument("--commit", help="default: the commit of the repository")
    build.add_argument("--repository", default="SmallAIOS/SmallAIOS")
    check = commands.add_parser("check")
    check.add_argument("archive")
    name = commands.add_parser("name")
    name.add_argument("--version", required=True)
    args = parser.parse_args(argv)
    root = pathlib.Path(args.root).resolve()
    try:
        if args.command == "check":
            return report(root, args.archive, args.firmware_check)
        entry = archive_entry(root, args.list)
        if args.command == "name":
            print(archive_name(entry, args.version))
            return 0
        archive_name(entry, args.version)
        if not release_files.REPOSITORY.match(args.repository):
            raise ArchiveError(f"not a repository like owner/name: {args.repository!r}")
        kernel = pathlib.Path(args.efi) if args.efi else build_kernel(root, entry)
        if not kernel.is_file():
            raise ArchiveError(f"no such kernel: {kernel}")
        out_dir = pathlib.Path(args.out)
        if not out_dir.is_absolute():
            out_dir = root / out_dir
        commit = args.commit if args.commit is not None else commit_of(root)
        target = write_archive(root, entry, args.version, kernel, out_dir, commit, args.repository)
        print(f"orin-archive: wrote {target}: {target.stat().st_size} bytes, "
              f"sha256 {sha256(target.read_bytes())}")
        return report(root, target, args.firmware_check)
    except ArchiveError as error:
        print(f"orin-archive: ERROR: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
