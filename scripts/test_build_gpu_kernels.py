#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Tests for build_gpu_kernels.py. They need the pinned Rust compiler with
rust-src, but no GPU. Those that need ptxas are skipped without it."""

import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import build_gpu_kernels as builder

SCRIPT = Path(builder.__file__)
SOURCE = builder.ROOT / "gpu-kernels"
PTXAS = Path(os.environ.get("PTXAS", "/usr/local/cuda-12.6/bin/ptxas"))
HEADER = "\n.version 7.4\n.target sm_87\n.address_size 64\n"


def ptx(body, barriers=0, name="k", more=""):
    return (f"{HEADER}// smallaios-kernel k barriers={barriers}\n{more}\n"
            f".visible .entry {name}(\n\t.param .u32 {name}_param_0\n)\n{{\n{body}\n}}\n")


class CheckPtx(unittest.TestCase):
    def passes(self, text, kernels):
        self.assertEqual(builder.check_ptx(text, "sm_87"), kernels)

    def refused(self, text, why):
        with self.assertRaisesRegex(builder.Refused, why):
            builder.check_ptx(text, "sm_87")

    def test_barrier_on_every_way(self):
        self.passes(ptx("bar.sync \t0;\nret;", 1), {"k": 1})
        # A condition before it and after it, a loop on both sides.
        self.passes(ptx("""
            .reg .pred %p<3>;
            @%p1 bra $L_2;
            $L_1: add.s32 %r1, %r1, 1; @!%p2 bra $L_1;
            $L_2: { .reg .b32 at; mov.b32 at, x; }
            bar.sync 0;
            @%p1 bra $L_4;
            $L_3:
            .pragma "nounroll";
            @%p2 bra.uni $L_3;
            $L_4: ret;""", 1), {"k": 1})
        self.passes(ptx("bar.sync 0; bar.sync 0; ret;", 2), {"k": 2})
        # Not code.
        self.passes(ptx("// bar.sync 0;\n/* call f; */ .pragma \"a; bar.sync 0;\"; ret;"), {"k": 0})
        self.passes(ptx("$L_1: bra.uni $L_1;"), {"k": 0})

    def test_number_of_barriers(self):
        self.refused(ptx("ret;", 1), "kernel k: declares 1 barriers, and the PTX holds 0")
        self.refused(ptx("bar.sync 0; ret;"), "declares 0 barriers, and the PTX holds 1")
        self.refused(ptx("bar.sync 0; bar.sync 0; ret;", 1), "holds 2")
        # Copied to both sides of a condition: once on each way, but twice there.
        self.refused(ptx("@%p1 bra $L_1; bar.sync 0; ret; $L_1: bar.sync 0; ret;", 1), "holds 2")

    def test_place_of_barriers(self):
        self.refused(ptx("@%p1 bra $L_1; bar.sync 0; $L_1: ret;", 1), "under a condition")
        self.refused(ptx("@%p1 ret; bar.sync 0; ret;", 1), "under a condition")
        self.refused(ptx("@%p1 bra $L_1; bar.sync 0; ret; $L_1: bar.sync 0; ret;", 2), "condition")
        self.refused(ptx("$L_1: bar.sync 0; @%p1 bra $L_1; ret;", 1), "in a loop")
        self.refused(ptx("$L_1: bar.sync 0; bra $L_1;", 1), "in a loop")

    def test_other_barriers(self):
        for other in ("@%p1 bar.sync 0", "bar.sync 1", "bar.sync 0, 4", "bar.warp.sync 0xffffffff",
                      "barrier.sync 0", "bar.red.popc.u32 %r1, 0, %p1", "bar.arrive 0, 4"):
            self.refused(ptx(f"{other}; ret;", 1), "unknown kind of barrier")

    def test_calls(self):
        self.refused(ptx("call.uni panic, (); ret;"), "kernel k: holds a call")
        self.refused(ptx("@%p1 call (r), f, (p); ret;"), "holds a call")
        self.refused(ptx("{ call.uni f, ();\n} ret;"), "holds a call")
        self.refused(ptx("brx.idx %r1, table; ret;"), "holds a brx")
        for function in (".extern .func panic() ;", ".visible .func f() { ret; }", ".func f() { ret; }"):
            self.refused(ptx("ret;", more=function), "more than kernels and shared memory.*panic")

    def test_unknown(self):
        self.passes(ptx("ret;", more=".shared .align 16 .b8 s[4096];"), {"k": 0})
        self.refused(ptx("ret;", more=".global .align 4 .b8 s[4];"), "more than kernels")
        self.refused(ptx(".local .align 4 .b8 depot[4]; ret;"), "unknown statement")
        self.refused(ptx("bra $L_9;"), "unknown branch target")
        self.refused(ptx("$L_1: $L_1: ret;"), "there twice")
        self.refused(ptx("mov.b32 %r1, 0;"), "runs past its end")
        self.refused(ptx("@%p1 ret;"), "runs past its end")
        self.refused(ptx(""), "is empty")
        self.refused(ptx("ret;")[:-3], "has no end")

    def test_declarations(self):
        self.refused(ptx("ret;", name="other"), "differ: k, other")
        self.refused(ptx("ret;") + "// smallaios-kernel l barriers=0\n", "differ: l")
        self.refused(ptx("ret;") + "// smallaios-kernel k barriers=0\n", "declared twice")
        self.refused(ptx("ret;") + ptx("ret;")[len(HEADER) :].split("\n", 1)[1], "there twice")
        self.refused(HEADER, "no kernel")

    def test_header(self):
        for old, new in (("7.4", "8.0"), ("sm_87", "sm_86"), ("sm_87", "sm_87, debug"), ("64", "32")):
            self.refused(ptx("ret;").replace(old, new, 1), "not version 7.4 for sm_87")
        self.refused("", "not version")


class Build(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory(prefix="gpu-kernels-test-")
        self.addCleanup(temporary.cleanup)
        self.directory = Path(temporary.name)
        self.out = self.directory / "out"

    def build(self, *options, **environment):
        done = subprocess.run([sys.executable, SCRIPT, "--out", self.out, *options],
                              capture_output=True, text=True, check=False,
                              env={**os.environ, **environment})
        return done.returncode, done.stdout + done.stderr

    def copy(self, name="copy", more="", change=("", "")):
        copy = self.directory / name
        shutil.copytree(SOURCE, copy, ignore=shutil.ignore_patterns("target"))
        library = copy / "src/lib.rs"
        text = library.read_text()
        self.assertIn(change[0], text)
        library.write_text(text.replace(*change, 1) + more)
        return copy

    def fake(self, name, says):
        tool = self.directory / name
        tool.write_text(f"#!/bin/sh\necho '{says}'\n")
        tool.chmod(0o755)
        return tool

    def test_our_kernels(self):
        for gpu in builder.GPUS:
            code, said = self.build("--ptx-only", "--gpu", gpu)
            self.assertEqual(code, 0, said)
            self.assertIn("block_dot, endless, mv_panel, pass_on, vector_add, write_last", said)
            self.assertEqual([f.name for f in self.out.glob(f"*{gpu}*")], [f"kernels-{gpu}.ptx"])

    def test_the_place_and_the_environment_do_not_matter(self):
        first = builder.build(ptx_only=True)[1]
        code, said = self.build("--ptx-only", "--source", str(self.copy()), RUSTFLAGS="-Copt-level=0",
                                CARGO_PROFILE_RELEASE_OPT_LEVEL="0", CARGO_BUILD_TARGET="x")
        self.assertEqual(code, 0, said)
        self.assertEqual((self.out / "kernels-sm_87.ptx").read_text(), first)

    def test_a_panic_is_refused(self):
        source = self.copy(more="""
            declare_kernel!(bad, barriers = 0);
            /// # Safety
            /// None.
            #[no_mangle]
            pub unsafe extern "ptx-kernel" fn bad(out: *mut u32, n: u32) {
                *out = 1000 / n;
            }""")
        code, said = self.build("--ptx-only", "--source", str(source))
        self.assertEqual(code, 1, said)
        self.assertRegex(said, "ERROR: the PTX holds more than kernels.*panic")

    def test_a_wrong_declaration_is_refused_and_leaves_no_image(self):
        self.out.mkdir()
        for end in ("ptx", "cubin", "manifest"):
            (self.out / f"kernels-sm_87.{end}").write_text("older")
        source = self.copy(change=("pass_on, barriers = 1", "pass_on, barriers = 2"))
        code, said = self.build("--ptx-only", "--source", str(source))
        self.assertEqual(code, 1, said)
        self.assertIn("ERROR: kernel pass_on: declares 2 barriers, and the PTX holds 1", said)
        self.assertEqual(list(self.out.iterdir()), [])

    def test_a_barrier_under_a_condition_is_refused(self):
        source = self.copy(change=("    barrier();", "    if threads() > 1 {\n        barrier();\n    }"))
        code, said = self.build("--ptx-only", "--source", str(source))
        self.assertEqual(code, 1, said)
        self.assertRegex(said, "ERROR: kernel block_dot: (a barrier stands under|declares 1)")

    def test_a_wrong_rust_compiler_is_refused(self):
        wrong = "rustc 1.96.0-nightly (000000000 2026-03-01)"
        self.fake("rustc", wrong)
        code, said = self.build("--ptx-only", PATH=f"{self.directory}:{os.environ['PATH']}")
        self.assertEqual(code, 1, said)
        self.assertIn(f"wrong Rust compiler: found '{wrong}', need '{builder.RUSTC}'", said)

    def test_a_wrong_ptxas_is_refused(self):
        wrong = "Cuda compilation tools, release 12.8, V12.8.93"
        code, said = self.build("--ptxas", str(self.fake("ptxas", wrong)))
        self.assertEqual(code, 1, said)
        self.assertIn(f"is '{wrong}', need '{builder.PTXAS}'", said)
        code, said = self.build("--ptxas", str(self.directory / "none"))
        self.assertEqual(code, 1, said)
        self.assertIn("No such file", said)

    @unittest.skipUnless(PTXAS.exists(), "needs ptxas")
    def test_two_clean_builds_are_the_same(self):
        for gpu in builder.GPUS:
            first = builder.build(gpu, ptxas=PTXAS)
            second = builder.build(gpu, self.copy(gpu), PTXAS)
            self.assertEqual(first, second)
            self.assertEqual(first[2][:4], b"\x7fELF")
            self.assertIn(f"image {builder.summary(first[2])} kernels-{gpu}.cubin\n", first[3])

    @unittest.skipUnless(PTXAS.exists(), "needs ptxas")
    def test_what_ptxas_warns_about_is_refused(self):
        stack = ptx("""
            .local .align 4 .b8 stack[64];
            .reg .b32 r; .reg .b32 at; .reg .b64 out;
            ld.param.u32 r, [k_param_0];
            mov.b32 at, stack;
            add.u32 at, at, r;
            st.local.b32 [at], r;
            ld.local.b32 r, [stack+4];
            cvt.u64.u32 out, r;
            st.global.b32 [out], r;
            ret;""")
        with self.assertRaisesRegex(builder.Refused, "(?i)ptxas.*local memory"):
            builder.assemble(stack, "sm_87", PTXAS, self.directory)


if __name__ == "__main__":
    unittest.main()
