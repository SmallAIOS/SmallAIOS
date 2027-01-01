#!/usr/bin/env python3
"""Tests for the Orin NX release archive and its check.

They build no kernel: a stand-in with the header of a UEFI program is packed.
Each planted file is a stand-in made here; none is NVIDIA's or a real model.
"""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import contextlib
import hashlib
import io
import os
import pathlib
import re
import shlex
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
import unittest.mock
import zipfile

sys.dont_write_bytecode = True
HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import orin_archive  # noqa: E402  (same folder)

REPOSITORY = HERE.parent
SCRIPT = HERE / "orin_archive.py"
NAME = "smallaios-orin-nx-v0.3.0.zip"


def uefi_program(more=b""):
    """The smallest file that the check takes for a UEFI program for AArch64."""
    data = bytearray(0x200)
    data[0:2] = b"MZ"
    struct.pack_into("<I", data, 0x3C, 0x40)
    data[0x40:0x44] = b"PE\0\0"
    struct.pack_into("<H", data, 0x44, 0xAA64)
    struct.pack_into("<H", data, 0x40 + 24, 0x20B)
    struct.pack_into("<H", data, 0x40 + 24 + 68, 10)
    return bytes(data) + more


def gpu_image():
    """The first 20 bytes of an ELF file for machine 190, and some more."""
    return b"\x7fELF\x02\x01\x01\x33\x07" + bytes(7) + b"\x02\x00\xbe\x00" + bytes(64)


def safetensors():
    header = b'{"weight":{"dtype":"F32","shape":[1],"data_offsets":[0,4]}}'
    return struct.pack("<Q", len(header)) + header + bytes(4)


class OrinArchiveTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="orin-archive-test-")
        self.addCleanup(temporary.cleanup)
        self.work = pathlib.Path(temporary.name)
        self.kernel = self.work / "kernel.efi"
        self.kernel.write_bytes(uefi_program())
        self.out = self.work / "out"

    def run_script(self, *arguments):
        return subprocess.run([sys.executable, str(SCRIPT), *arguments],
                              capture_output=True, text=True, check=False)

    def build(self, kernel=None):
        result = self.run_script("build", "--version", "0.3.0", "--out", str(self.out),
                                 "--efi", str(kernel or self.kernel), "--commit", "c" * 40)
        return result, self.out / NAME

    def good_archive(self):
        result, archive = self.build()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return archive

    def changed(self, add=None, remove=(), replace=None):
        """A copy of the good archive with files added, removed or replaced."""
        source = self.good_archive()
        target = self.work / "changed" / NAME
        target.parent.mkdir(exist_ok=True)
        with zipfile.ZipFile(source) as old, zipfile.ZipFile(target, "w") as new:
            for info in old.infolist():
                if info.filename in remove:
                    continue
                data = old.read(info.filename)
                if replace and info.filename in replace:
                    data = replace[info.filename]
                new.writestr(info, data)
            for name, data in (add or {}).items():
                new.writestr(name, data)
        return target

    def assert_refused(self, archive, *messages, firmware_check=None):
        options = ["--firmware-check", str(firmware_check)] if firmware_check else []
        result = self.run_script(*options, "check", str(archive))
        output = result.stdout + result.stderr
        self.assertEqual(result.returncode, 1, output)
        for message in messages:
            self.assertIn(message, output)
        self.assertIn("is refused", output)

    # ── The good archive ────────────────────────────────────────────────

    def test_the_archive_has_exactly_its_files(self):
        archive = self.good_archive()
        with zipfile.ZipFile(archive) as packed:
            self.assertEqual(sorted(packed.namelist()), [
                "EFI/BOOT/BOOTAA64.EFI", "LICENSE.txt", "LICENSES/Inter-OFL-1.1.txt",
                "LICENSES/MIT-nvgpu.txt", "README.txt",
            ])
            self.assertEqual(packed.read("EFI/BOOT/BOOTAA64.EFI"), self.kernel.read_bytes())
            self.assertEqual(packed.read("LICENSE.txt"), (REPOSITORY / "LICENSE").read_bytes())
            readme = packed.read("README.txt").decode("utf-8")
        self.assertIn(hashlib.sha256(self.kernel.read_bytes()).hexdigest(), readme)
        self.assertIn("c" * 40, readme)
        self.assertIn(orin_archive.WARNING, readme.splitlines()[2])
        self.assertIn("/blob/v0.3.0/docs/jetson-orin-uefi-boot.md", readme)
        self.assertNotIn("\n", readme.replace("\r\n", ""))
        result = self.run_script("check", str(archive))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("PASS: no GPU firmware or compiled GPU kernel among 5 files", result.stdout)
        self.assertIn(f"PASS: {NAME} holds its 5 files", result.stdout)

    def test_the_same_input_gives_the_same_archive(self):
        first = self.good_archive().read_bytes()
        shutil.rmtree(self.out)
        self.assertEqual(self.good_archive().read_bytes(), first)

    def test_another_commit_changes_the_archive_but_not_the_kernel(self):
        # Step 7 of docs/release-runbook.md compares the kernel of the draft
        # with the one of the rehearsal. The commits differ, so the zips do.
        packed = []
        for commit in ("1" * 40, "2" * 40):
            out = self.work / commit
            result = self.run_script("build", "--version", "0.3.0", "--out", str(out),
                                     "--efi", str(self.kernel), "--commit", commit)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            with zipfile.ZipFile(out / NAME) as archive:
                packed.append(((out / NAME).read_bytes(), archive.read("EFI/BOOT/BOOTAA64.EFI")))
        self.assertNotEqual(packed[0][0], packed[1][0])
        self.assertEqual(packed[0][1], packed[1][1])

    def test_the_readme_names_files_that_exist(self):
        text = orin_archive.readme_text("0.3.0", "c" * 40, "0" * 64, 1, "SmallAIOS/SmallAIOS")
        for path in re.findall(r"`(scripts/[^`]+)`", text) + [orin_archive.GUIDE]:
            self.assertTrue((REPOSITORY / path).is_file(), path)
        plain = [line for line in text.splitlines() if "https://" not in line]
        self.assertLess(max(len(line) for line in plain), 81)

    def test_the_name_comes_from_the_release_list(self):
        result = self.run_script("name", "--version", "0.3.0")
        self.assertEqual(result.stdout.strip(), NAME)
        self.assertEqual(self.run_script("name", "--version", "v0.3.0").returncode, 2)

    def test_the_build_is_the_one_of_the_justfile(self):
        entry = orin_archive.archive_entry(REPOSITORY)
        justfile = (REPOSITORY / "Justfile").read_text(encoding="utf-8")
        recipe = justfile.split("\nbuild-kernel-uefi-gpu-llm:\n")[1].splitlines()[0]
        recipe = recipe.replace("{{cargo}}", "cargo").replace(
            "{{build_std}}", " ".join(orin_archive.BUILD_STD))
        words = shlex.split(recipe)
        self.assertEqual(words[0], f"RUSTFLAGS={entry['rustflags']}")
        self.assertEqual(words[1:], ["cargo", *orin_archive.cargo_build_arguments(entry)])
        build_std = re.search(r'^build_std := "([^"]+)"', justfile, re.MULTILINE).group(1)
        self.assertEqual(build_std.split(), orin_archive.BUILD_STD)

    def test_ci_and_the_release_workflow_call_this_script(self):
        for workflow in ("ci.yml", "release.yml"):
            text = (REPOSITORY / ".github/workflows" / workflow).read_text(encoding="utf-8")
            self.assertIn("python3 scripts/orin_archive.py build --version", text, workflow)
            self.assertNotIn("zip -r", text, workflow)
        release = (REPOSITORY / ".github/workflows/release.yml").read_text(encoding="utf-8")
        self.assertIn("python3 scripts/orin_archive.py check", release)

    # ── What the check must refuse ──────────────────────────────────────

    def test_a_file_with_the_name_of_a_firmware_file(self):
        for name in ("gpu/firmware/fecs_encrypt_prod.bin", "FECS_ENCRYPT_PROD.BIN"):
            archive = self.changed(add={name: b"a stand-in, not the file"})
            self.assert_refused(archive, "has the name of a firmware file",
                                "does not belong into the archive")

    def test_a_firmware_file_under_another_name(self):
        """By checksum. The real files are not here, so the real script runs
        beside a list that names a stand-in."""
        stand_in = bytes(range(256)) * 3
        scripts = self.work / "scripts"
        scripts.mkdir()
        shutil.copy(HERE / "check-no-gpu-firmware.sh", scripts)
        (scripts / "orin-gpu-firmware.list").write_text(
            f"{hashlib.sha256(stand_in).hexdigest()} {len(stand_in)} stand_in_prod.bin 4\n",
            encoding="utf-8")
        check = scripts / "check-no-gpu-firmware.sh"
        archive = self.changed(add={"notes.txt": stand_in})
        self.assert_refused(archive, "notes.txt is the firmware file stand_in_prod.bin",
                            firmware_check=check)
        archive = self.changed(replace={"LICENSES/MIT-nvgpu.txt": stand_in})
        self.assert_refused(archive, "is the firmware file stand_in_prod.bin",
                            firmware_check=check)

    def test_a_compiled_gpu_kernel(self):
        self.assert_refused(self.changed(add={"gpu/kernels-sm_87.cubin": b"anything"}),
                            "is a compiled GPU kernel")
        self.assert_refused(self.changed(add={"picture.png": gpu_image()}),
                            "picture.png is a compiled GPU kernel")
        self.assert_refused(self.changed(replace={"LICENSE.txt": gpu_image()}),
                            "LICENSE.txt is a compiled GPU kernel")

    def test_a_compiled_gpu_kernel_inside_the_kernel(self):
        kernel = uefi_program(b"some code\n" + bytes(100) + gpu_image())
        archive = self.changed(replace={"EFI/BOOT/BOOTAA64.EFI": kernel})
        self.assert_refused(archive, "'EFI/BOOT/BOOTAA64.EFI' holds a compiled GPU kernel")

    def test_a_model_file(self):
        self.assert_refused(self.changed(add={"model/model.safetensors": b"x"}),
                            "has the name of a model file")
        self.assert_refused(self.changed(add={"model/tokenizer.json": b"{}"}),
                            "has the name of a model file")
        self.assert_refused(self.changed(add={"data.bin": safetensors()}),
                            "'data.bin' is a safetensors file")
        self.assert_refused(self.changed(add={"data.bin": b"GGUF\x03\0\0\0" + bytes(32)}),
                            "'data.bin' is a GGUF model")
        self.assert_refused(self.changed(add={"data.bin": b"\x08\x08\x12\x07pytorch" + bytes(32)}),
                            "'data.bin' is an ONNX model")
        self.assert_refused(self.changed(replace={"README.txt": safetensors()}),
                            "'README.txt' is a safetensors file")

    def test_a_model_by_its_checksum(self):
        weights = orin_archive.model_checksums(REPOSITORY)
        self.assertIn("21bc1ccaf0eb6a8a503addd93cb7422df71129de0a641a5525e4a665813b6dfc", weights)
        folder = self.work / "unpacked"
        folder.mkdir()
        (folder / "a.bin").write_bytes(b"weights")
        found = orin_archive.content_problems(
            REPOSITORY, folder, ["a.bin"], {hashlib.sha256(b"weights").hexdigest(): "publisher/model"})
        self.assertEqual(found, ["'a.bin' is the model file publisher/model"])

    def test_an_archive_inside_the_archive(self):
        inner = io.BytesIO()
        with zipfile.ZipFile(inner, "w") as packed:
            packed.writestr("fecs_encrypt_prod.bin", b"hidden")
        self.assert_refused(self.changed(add={"extra.dat": inner.getvalue()}),
                            "'extra.dat' is a zip archive")
        self.assert_refused(self.changed(add={"extra.dat": b"\x1f\x8b\x08" + bytes(20)}),
                            "'extra.dat' is a gzip file")

    def test_something_appended_to_a_text(self):
        """A firmware file or a model behind a licence text has another
        checksum and no telling first bytes; only the comparison finds it."""
        licence = (REPOSITORY / "LICENSE").read_bytes()
        hidden = bytes(range(256)) * 64
        self.assert_refused(self.changed(replace={"LICENSE.txt": licence + hidden}),
                            "'LICENSE.txt' is not the file LICENSE of the repository")
        self.assert_refused(self.changed(replace={"LICENSES/MIT-nvgpu.txt": licence}),
                            "'LICENSES/MIT-nvgpu.txt' is not the file LICENSES/MIT-nvgpu.txt")
        self.assert_refused(
            self.changed(replace={"LICENSES/Inter-OFL-1.1.txt": licence + safetensors()}),
            "'LICENSES/Inter-OFL-1.1.txt' is not the file assets/brand/Inter-LICENSE.txt")

    def test_something_appended_to_the_readme(self):
        with zipfile.ZipFile(self.good_archive()) as packed:
            readme = packed.read("README.txt")
        self.assertLess(len(readme), orin_archive.README_LIMIT // 2)
        self.assert_refused(self.changed(replace={"README.txt": readme + b"x" * 16384}),
                            "something is appended to it")
        self.assert_refused(self.changed(replace={"README.txt": readme + bytes(8)}),
                            "'README.txt' is not a text: it holds a zero byte")
        self.assert_refused(self.changed(replace={"README.txt": readme + b"\xff\xfe"}),
                            "'README.txt' is not a text: it is not UTF-8")

    def rewritten(self, change):
        """A copy of the good archive file with its bytes changed by `change`."""
        target = self.work / "rewritten" / NAME
        target.parent.mkdir(exist_ok=True)
        target.write_bytes(change(self.good_archive().read_bytes()))
        return target

    def test_bytes_in_front_of_the_archive(self):
        for hidden in (bytes(range(256)) * 64, gpu_image(), safetensors()):
            archive = self.rewritten(lambda raw, hidden=hidden: hidden + raw)
            self.assertTrue(zipfile.is_zipfile(archive))
            self.assert_refused(archive, "bytes in front of the first entry")

    def test_a_comment_of_the_archive(self):
        def with_comment(raw):
            hidden = bytes(range(256)) * 16
            self.assertEqual(raw[-2:], b"\0\0")
            return raw[:-2] + struct.pack("<H", len(hidden)) + hidden
        archive = self.rewritten(with_comment)
        with zipfile.ZipFile(archive) as packed:
            self.assertEqual(len(packed.comment), 4096)
            self.assertIsNone(packed.testzip())
        self.assert_refused(archive, "the archive has a comment of 4096 bytes")

    def test_bytes_between_the_entries(self):
        """Put behind the last entry, with the list of entries moved on, so
        every tool still unpacks the five files."""
        hidden = bytes(range(256)) * 16

        def with_gap(raw):
            list_size, list_start = struct.unpack_from("<II", raw, len(raw) - 22 + 12)
            end = bytearray(raw[list_start + list_size:])
            struct.pack_into("<I", end, 16, list_start + len(hidden))
            return raw[:list_start] + hidden + raw[list_start:list_start + list_size] + bytes(end)
        archive = self.rewritten(with_gap)
        with zipfile.ZipFile(archive) as packed:
            self.assertEqual(len(packed.namelist()), 5)
            self.assertIsNone(packed.testzip())
        self.assert_refused(archive, "4096 bytes between the last entry and the list of entries")

    def test_an_extra_field_or_a_comment_of_an_entry(self):
        source = self.good_archive()
        for field in ("extra", "comment"):
            target = self.work / field / NAME
            target.parent.mkdir()
            with zipfile.ZipFile(source) as old, zipfile.ZipFile(target, "w") as new:
                for info in old.infolist():
                    data = old.read(info.filename)
                    if info.filename == "LICENSE.txt" and field == "extra":
                        info.extra = struct.pack("<HH", 0x7A7A, 1024) + bytes(range(256)) * 4
                    if info.filename == "LICENSE.txt" and field == "comment":
                        info.comment = bytes(range(32, 127)) * 8
                    new.writestr(info, data)
            self.assert_refused(target, "'LICENSE.txt' has a comment or an extra field")

    def test_any_other_file_and_a_missing_file(self):
        self.assert_refused(self.changed(add={"gpu/step.txt": b"8\n"}),
                            "'gpu/step.txt' does not belong into the archive")
        self.assert_refused(self.changed(remove=("LICENSES/Inter-OFL-1.1.txt",)),
                            "'LICENSES/Inter-OFL-1.1.txt' is missing")
        self.assert_refused(self.changed(add={"../outside.txt": b"x"}),
                            "has a path that leaves the archive")

    def test_a_kernel_that_is_none(self):
        self.assert_refused(self.changed(replace={"EFI/BOOT/BOOTAA64.EFI": b"MZ" + bytes(600)}),
                            "is not a UEFI program for AArch64",
                            "does not name the SHA-256 of the kernel")
        large = uefi_program(bytes(orin_archive.KERNEL_LIMIT))
        self.assert_refused(self.changed(replace={"EFI/BOOT/BOOTAA64.EFI": large}),
                            "something is built into the kernel")

    def test_not_an_archive(self):
        plain = self.work / "plain.zip"
        plain.write_bytes(b"not a zip")
        self.assert_refused(plain, "is not a zip archive")
        self.assertEqual(self.run_script("check", str(self.work / "none.zip")).returncode, 2)

    def test_a_broken_firmware_check_is_no_pass(self):
        broken = self.work / "broken.sh"
        broken.write_text("exit 0\n", encoding="utf-8")
        result = self.run_script("--firmware-check", str(broken), "check", str(self.good_archive()))
        self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
        self.assertIn("did not say PASS", result.stderr)

    def test_colours_of_cargo_do_not_look_like_a_foreign_crate(self):
        # CI sets CARGO_TERM_COLOR=always. This stand-in for Cargo then does
        # what Cargo does: it colours the mark of a crate it has shown before.
        cargo = self.work / "cargo"
        cargo.write_text(
            "#!/bin/sh\n"
            "echo 'own v0.3.0 (/repository/own)'\n"
            "case \" $* \" in\n"
            "  *' --color never '*) echo 'own v0.3.0 (/repository/own) (*)' ;;\n"
            "  *) printf 'own v0.3.0 (/repository/own) \\033[33m\\033[2m(*)\\033[0m\\n' ;;\n"
            "esac\n", encoding="utf-8")
        cargo.chmod(0o755)
        path = f"{self.work}{os.pathsep}{os.environ['PATH']}"
        entry = orin_archive.archive_entry(REPOSITORY)
        with unittest.mock.patch.dict(os.environ, {"PATH": path}):
            with contextlib.redirect_stdout(io.StringIO()) as said:
                orin_archive.only_own_crates(REPOSITORY, entry)
        self.assertIn("links 1 crates", said.getvalue())


if __name__ == "__main__":
    unittest.main()
