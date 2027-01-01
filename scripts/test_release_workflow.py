#!/usr/bin/env python3
"""Tests for what `.github/workflows/release.yml` must never lose."""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import pathlib
import re
import unittest

REPOSITORY = pathlib.Path(__file__).resolve().parent.parent


class WorkflowTests(unittest.TestCase):
    """What release.yml must never lose: nothing is public before the owner publishes."""

    def setUp(self):
        self.text = (REPOSITORY / ".github/workflows/release.yml").read_text(encoding="utf-8")

    def job(self, name):
        start = self.text.index(f"\n  {name}:\n")
        following = [self.text.find(f"\n  {other}:\n", start + 1)
                     for other in ("draft", "publish-container", "assemble")]
        ends = [position for position in following if position > start]
        return self.text[start:min(ends) if ends else len(self.text)]

    def test_only_the_draft_job_may_write_to_the_repository(self):
        self.assertEqual(self.text.count("contents: write"), 1)
        self.assertIn("contents: write", self.job("draft"))

    def test_a_release_is_created_only_as_a_draft(self):
        self.assertEqual(self.text.count("gh release create"), 1)
        draft = self.job("draft")
        self.assertIn("gh release create", draft)
        self.assertIn("options=(--draft --verify-tag", draft)
        self.assertNotIn("action-gh-release", self.text)
        self.assertNotIn("draft: false", self.text)

    def test_only_the_publish_job_pushes_an_image(self):
        self.assertEqual(self.text.count("push: true"), 1)
        self.assertEqual(self.text.count("packages: write"), 1)
        publish = self.job("publish-container")
        self.assertIn("push: true", publish)
        self.assertIn("packages: write", publish)
        self.assertIn("if: needs.plan.outputs.mode == 'publish'", publish)

    def test_the_check_comes_before_the_draft(self):
        self.assertIn("needs: [plan, assemble]", self.job("draft"))
        assemble = self.job("assemble")
        for job in ("build-kernels", "orin-archive", "test-linux", "test-macos", "licences",
                    "container-build"):
            self.assertIn(job, assemble.split("needs: [")[1].split("]")[0])
        self.assertIn("release_files.py assemble", assemble)

    def test_each_test_result_names_its_runner(self):
        text = re.sub(r"\s+", " ", self.text)
        for runner in ("linux", "macos"):
            self.assertIn(f'--name test-result-{runner}.txt --commit "$GITHUB_SHA" '
                          f"--log test-run.log --runner {runner}", text)
        self.assertEqual(text.count("release_files.py test-result"), 2)

    def test_the_orin_archive_is_checked_before_the_draft(self):
        build = self.job("orin-archive")
        self.assertIn("python3 scripts/orin_archive.py build --version \"$VERSION\"", build)
        self.assertIn("python3 scripts/test_orin_archive.py", build)
        assemble = self.job("assemble")
        self.assertIn("python3 scripts/orin_archive.py check", assemble)
        self.assertLess(assemble.index("release_files.py assemble"),
                        assemble.index("orin_archive.py check"))
        self.assertLess(assemble.index("orin_archive.py check"),
                        assemble.index("Upload the release files"))

    def test_a_tag_gives_a_draft_only_on_main(self):
        plan = self.job("plan")
        self.assertIn("fetch-depth: 0", plan)
        self.assertIn("if: steps.plan.outputs.mode == 'draft'", plan)
        self.assertIn('git merge-base --is-ancestor "$commit" origin/main', plan)

    def test_the_release_page_gets_the_text_with_full_links(self):
        self.assertIn("release_files.py release-text", self.job("assemble"))
        draft = self.job("draft")
        self.assertIn("--notes-file release-text/notes.md", draft)
        self.assertNotIn("--notes-file \"docs/", draft)

    def test_latest_is_decided_from_the_published_releases(self):
        publish = self.job("publish-container")
        self.assertIn("--json isPrerelease", publish)
        self.assertIn("gh release list --exclude-drafts --exclude-pre-releases", publish)
        self.assertIn("release_files.py image-tags", publish)
        self.assertNotIn(":latest", self.text)

    def test_no_expression_inside_a_shell_step(self):
        in_run = False
        indent = 0
        for number, line in enumerate(self.text.splitlines(), start=1):
            stripped = line.lstrip()
            depth = len(line) - len(stripped)
            if in_run and stripped and depth <= indent:
                in_run = False
            if in_run or stripped.startswith(("run:", "- run:")):
                self.assertNotIn("${{", line, f"line {number}")
            if stripped.startswith(("run: |", "run: >", "- run: |", "- run: >")):
                in_run = True
                indent = depth

    def test_steps_stop_when_a_tool_in_a_pipe_fails(self):
        self.assertEqual(self.text.count("\ndefaults:\n  run:\n    shell: bash\n"), 1)

    def test_no_workflow_has_a_top_level_key_twice(self):
        # GitHub does not start such a file, and PyYAML reads it without a word.
        for path in sorted((REPOSITORY / ".github/workflows").glob("*.y*ml")):
            keys = re.findall(r"^([A-Za-z_-]+):", path.read_text(encoding="utf-8"), re.M)
            twice = sorted({key for key in keys if keys.count(key) > 1})
            self.assertEqual(twice, [], f"{path.name} has these keys twice")


if __name__ == "__main__":
    unittest.main()
