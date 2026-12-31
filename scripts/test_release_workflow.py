#!/usr/bin/env python3
"""Tests for what `.github/workflows/release.yml` must never lose."""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import pathlib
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
        for job in ("build-kernels", "test-linux", "test-macos", "licences", "container-build"):
            self.assertIn(job, assemble.split("needs: [")[1].split("]")[0])
        self.assertIn("release_files.py assemble", assemble)

    def test_steps_stop_when_a_tool_in_a_pipe_fails(self):
        self.assertIn("defaults:\n  run:\n    shell: bash\n", self.text)


if __name__ == "__main__":
    unittest.main()
