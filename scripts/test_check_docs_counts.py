#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Tests for the document checker, on a small repository made for each test."""

import contextlib
import io
import os
import tempfile
import unittest

import check_docs_counts as checker

DIAGRAM = "@startuml\n[Kernel — Größe] --> [CPU]\n@enduml\n"

FILES = {
    "Cargo.toml": '[workspace]\nmembers = [\n    "kernel", # core\n    "tools/probe",\n    "xtask",\n]\n',
    "kernel/Cargo.toml": '[package]\nname = "smallaios-kernel"\n',
    "tools/probe/Cargo.toml": '[package]\nname = "probe"\n',
    "xtask/Cargo.toml": '[package]\nname = "xtask"\n',
    "onnx-rt/src/operators.rs": '''
impl Domain {
    pub fn parse_str(s: &str) -> Option<Self> { match s { "ai.onnx" => None, _ => None } }
}
    pub fn parse_str(name: &str) -> Option<Self> {
        match name {
            "Add" => Some(OpKind::Add),
            "Relu" => Some(OpKind::Relu),
            _ => None,
        }
    }
pub const SUPPORTED_OPS_INVENTORY: &[(&str, OperatorStatus)] = &[
    ("Add", OperatorStatus::Implemented),
    (
        "Relu",
        OperatorStatus::Implemented,
    ),
    ("Xor", OperatorStatus::Planned(Phase::P4)),
];
''',
    "kernel/src/syscall/mod.rs": '''
pub mod nr {
    pub const MEM_ALLOC: usize = 0x00;
}
    table[nr::MEM_ALLOC] = memory::sys_mem_alloc as SyscallHandler;
''',
    ".github/workflows/ci.yml": '''jobs:
  coverage:
        run: cargo llvm-cov --fail-under-lines 85
  coverage-threshold:
        run: cargo llvm-cov --fail-under-lines 93
  change-gates:
''',
    "formal/README.md": "",
    "formal/models.toml": '''[tla]
models = [
    "Alpha",
    "Beta",
]

[spin]
folders = ["formal/spin", "formal/promela"]
''',
    "formal/tla/Alpha.tla": "",
    "formal/tla/Alpha.cfg": "",
    "formal/tla/Beta.tla": "",
    "formal/tla/Beta.cfg": "",
    "formal/tla/Unused.tla": "",
    "formal/spin/one.pml": "",
    "formal/spin/notes.md": "",
    "formal/promela/two.pml": "",
    "ci/test-matrix.toml": 'schema = 1\n[[group]]\nname = "default"\n'
                           'crates = ["smallaios-kernel"]\nmin_tests = 5000\n',
    "docs/architecture.puml": DIAGRAM,
    "docs/guide/start.md": "<!--count:syscalls-->1<!--/count--> number\n",
    "CLAUDE.md": "<!--count:tla-models-->2<!--/count--> models\n",
}

COUNTS = {
    "workspace-members": 3, "product-crates": 1, "tool-crates": 2, "onnx-operators": 2,
    "syscalls": 1, "tla-models": 2, "spin-models": 2, "test-crates": 1,
    "test-floor": 5000, "coverage-floor": 93,
}


def readme():
    numbers = "\n".join(f"<!--count:{name}-->{value:,}<!--/count--> {name}"
                        for name, value in COUNTS.items())
    return (f"# Project\n\n{numbers}\n\n"
            f"![picture](https://kroki.io/plantuml/svg/{checker.encode_diagram(DIAGRAM)})\n\n"
            "## Workspace Crates\n\n| Crate | Text |\n|---|---|\n"
            "| `smallaios-kernel` | a |\n| `probe` | b |\n| `xtask` | c |\n\n"
            "## Formal Verification\n\n- **One**: Alpha\n- **Two**: Beta\n")


class CheckerTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = folder.name
        for path, text in FILES.items():
            self.write(path, text)
        self.write("README.md", readme())

    def write(self, path, text):
        full = os.path.join(self.root, path)
        os.makedirs(os.path.dirname(full), exist_ok=True)
        with open(full, "w", encoding="utf-8") as fh:
            fh.write(text)

    def change(self, path, old, new):
        text = checker.read(self.root, path)
        self.assertEqual(text.count(old), 1, old)
        self.write(path, text.replace(old, new))

    def call(self, *options):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = checker.main(["--root", self.root, *options])
        return code, out.getvalue() + err.getvalue()

    def assert_reports(self, code, *words):
        result, output = self.call()
        self.assertEqual(result, code, output)
        for word in words:
            self.assertIn(word, output)

    def test_counts_follow_their_rules(self):
        counts = checker.derive_counts(self.root)
        self.assertEqual({name: value for name, (value, _) in counts.items()}, COUNTS)

    def test_correct_documents_pass(self):
        self.assertEqual(self.call()[0], 0)

    def test_wrong_number_fails_and_is_fixed(self):
        for path in ("CLAUDE.md", "README.md"):
            self.change(path, "<!--count:tla-models-->2<", "<!--count:tla-models-->19<")
        self.assert_reports(1, "CLAUDE.md:1: tla-models is 2, the text says '19'")
        self.assertEqual(self.call("--fix")[0], 0)
        self.assertEqual(checker.read(self.root, "README.md"), readme())
        self.assertEqual(checker.read(self.root, "CLAUDE.md"), FILES["CLAUDE.md"])

    def test_number_in_docs_folder_is_checked(self):
        self.change("docs/guide/start.md", "-->1<", "-->46<")
        self.assert_reports(1, "docs/guide/start.md:1: syscalls is 1")

    def test_number_in_rst_is_checked_and_fixed(self):
        good = "Text with |count-syscalls| numbers.\n\n.. |count-syscalls| replace:: 1\n"
        self.write("docs/index.rst", good.replace(":: 1", ":: 46"))
        self.assert_reports(1, "docs/index.rst:3: syscalls is 1, the text says '46'")
        self.assertEqual(self.call("--fix")[0], 0)
        self.assertEqual(checker.read(self.root, "docs/index.rst"), good)

    def test_unknown_or_undefined_number_in_rst_fails(self):
        self.write("docs/index.rst", ".. |count-planets| replace:: 8\n\n|count-syscalls|\n")
        self.assert_reports(1, "unknown count 'planets'",
                            "|count-syscalls| is used but not defined")

    def test_new_item_in_the_source_makes_the_number_wrong(self):
        self.write("formal/promela/three.pml", "")
        self.assert_reports(1, "spin-models is 3, the text says '2'")

    def test_unknown_marker_fails_even_with_fix(self):
        self.write("CLAUDE.md", "<!--count:planets-->8<!--/count-->")
        code, output = self.call("--fix")
        self.assertEqual(code, 1)
        self.assertIn("unknown count 'planets'", output)

    def test_broken_marker_never_loses_text(self):
        for text in ("<!--count:syscalls-->46 calls, <!--count:tla-models-->2<!--/count-->",
                     "46<!--/count--> calls", "<!--count:syscalls-->46 calls"):
            with self.subTest(text=text):
                self.write("CLAUDE.md", text)
                self.assertEqual(self.call("--fix")[0], 1)
                self.assertEqual(checker.read(self.root, "CLAUDE.md"), text)

    def test_number_without_marker_in_readme_fails(self):
        self.change("README.md", "<!--count:syscalls-->1<!--/count-->", "1")
        self.assert_reports(1, "README.md: no marker for syscalls")

    def test_changed_diagram_fails_and_the_link_is_fixed(self):
        changed = DIAGRAM.replace("CPU", "GPU")
        self.write("docs/architecture.puml", changed)
        self.assert_reports(1, "picture link does not decode")
        self.assertEqual(self.call("--fix")[0], 0)
        code = checker.LINK_RE.search(checker.read(self.root, "README.md")).group(1)
        self.assertEqual(checker.decode_diagram(code), changed)

    def test_damaged_link_is_reported_and_fixed(self):
        text = checker.read(self.root, "README.md")
        code = checker.LINK_RE.search(text).group(1)
        self.write("README.md", text.replace(code, code[:-8]))
        self.assert_reports(1, "picture link does not decode")
        self.assertEqual(self.call("--fix")[0], 0)

    def test_missing_link_fails(self):
        self.change("README.md", "https://kroki.io/", "https://example.org/")
        self.assert_reports(1, "expected one kroki.io picture link, found 0")

    def test_link_too_long_for_the_server_is_not_written(self):
        before = checker.read(self.root, "README.md")
        self.write("docs/architecture.puml", os.urandom(4000).hex())
        code, output = self.call("--fix")
        self.assertEqual(code, 1)
        self.assertIn("kroki.io accepts 4096", output)
        self.assertEqual(checker.read(self.root, "README.md"), before)

    def test_crate_table_must_match_the_workspace(self):
        self.change("README.md", "| `probe` |", "| `prober` |")
        self.assert_reports(1, "probe is missing", "prober is not in the source")

    def test_model_list_must_match_ci(self):
        self.change("README.md", "**Two**: Beta", "**Two**: Alpha, Unused")
        self.assert_reports(1, "Beta is missing", "Unused is not in the source",
                            "Alpha is listed twice")

    def test_source_that_disagrees_with_itself_is_an_error(self):
        cases = (
            ("onnx-rt/src/operators.rs", '("Add", OperatorStatus::Implemented)',
             '("Add", OperatorStatus::Planned(Phase::P2))', "lookup and inventory differ"),
            ("kernel/src/syscall/mod.rs", "table[nr::MEM_ALLOC]", "table[nr::MEM_FREE]",
             "numbers and dispatch table differ"),
            ("formal/models.toml", '    "Beta",\n', '    "Gone",\n',
             "formal/tla/Gone.tla is missing"),
            ("formal/models.toml", "[tla]", "[tlc]", "no list tla.models"),
            ("formal/models.toml", "[spin]", "[spin", "formal/models.toml:"),
            ("formal/models.toml", "folders =", "folder =", "no list spin.folders"),
            ("Cargo.toml", "members = [", "packages = [", "Cargo.toml: no block"),
            (".github/workflows/ci.yml", "--fail-under-lines 93", "", "no --fail-under-lines"),
        )
        for path, old, new, words in cases:
            with self.subTest(path=path, new=new):
                original = checker.read(self.root, path)
                self.change(path, old, new)
                self.assert_reports(2, words)
                self.write(path, original)


if __name__ == "__main__":
    unittest.main()
