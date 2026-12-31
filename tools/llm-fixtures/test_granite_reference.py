#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Tests for the margin that granite_reference.py calculates, and for the
committed fixture that holds it. No model, torch or transformers is needed.

    python3 tools/llm-fixtures/test_granite_reference.py
"""

import importlib.util
import json
import pathlib
import sys
import unittest

sys.dont_write_bytecode = True
HERE = pathlib.Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("granite_reference", HERE / "granite_reference.py")
granite_reference = importlib.util.module_from_spec(spec)
spec.loader.exec_module(granite_reference)

# The answer of the recorded question. It is written out here, so that a new
# run of the reference that gives other tokens fails this test.
RECORDED = [791, 6864, 315, 9822, 374, 12366, 13, 100257]


class Margin(unittest.TestCase):
    def test_margin_is_twice_the_largest_change_of_any_logit(self):
        exact = [[1.0, 9.0, 4.0, 0.0], [8.0, 2.0, 7.5, 0.0]]
        rounded = [[1.0, 9.25, 3.5, 0.0], [8.0, 2.0, 7.75, -1.5]]
        table, margin, basis = granite_reference.rounding_margin(exact, rounded, [1, 0])
        self.assertEqual(table, [[{"id": 1, "logit": 9.0}, {"id": 2, "logit": 4.0}],
                                 [{"id": 0, "logit": 8.0}, {"id": 2, "logit": 7.5}]])
        self.assertEqual(margin, 3.0)       # token 1, logit 3: 0.0 became -1.5
        self.assertEqual(basis["largest_change_all_logits"], 1.5)
        self.assertEqual(basis["largest_change_two_strongest"], 0.5)
        self.assertEqual(basis["margin_if_only_the_two_strongest_counted"], 1.0)
        self.assertEqual(basis["smallest_gap_float32"], 0.5)
        self.assertEqual([step["gap_float32"] for step in basis["steps"]], [5.0, 0.5])
        self.assertEqual([step["bfloat16_first_choice"] for step in basis["steps"]], [1, 0])
        self.assertEqual(basis["steps"][0]["bfloat16_logits"], [9.25, 3.5])

    def test_rounding_that_turns_a_choice_is_seen(self):
        _, margin, basis = granite_reference.rounding_margin([[5.0, 4.9]], [[4.75, 5.0]], [0])
        self.assertEqual(basis["steps"][0]["bfloat16_first_choice"], 1)
        self.assertGreater(margin, basis["smallest_gap_float32"])

    def test_wrong_tables_are_refused(self):
        for exact, rounded, generated in (
                ([[1.0, 2.0]], [[1.0, 2.0]], [0]),              # float32 chooses token 1
                ([[1.0, 2.0]], [[1.0, 2.0]], [1, 1]),           # a row is missing
                ([[1.0, 2.0]], [[1.0, 2.0, 3.0]], [1]),         # other width
                ([[1.0]], [[1.0]], [0])):                       # no second choice
            with self.assertRaises(SystemExit):
                granite_reference.rounding_margin(exact, rounded, generated)


class CommittedFixture(unittest.TestCase):
    def setUp(self):
        self.reference = json.loads((granite_reference.OUT / "reference.json").read_text())

    def test_the_recorded_answer_is_unchanged(self):
        self.assertEqual(self.reference["generated_ids"], RECORDED)
        self.assertEqual(len(self.reference["prompt_ids"]), 37)
        self.assertEqual(self.reference["activation_dtype"], "float32")

    def test_two_strongest_logits_at_each_token(self):
        top = self.reference["step_top_logits"]
        self.assertEqual(len(top), len(RECORDED))
        for row, token in zip(top, RECORDED):
            self.assertEqual(len(row), 2)
            self.assertEqual(row[0]["id"], token)
            self.assertNotEqual(row[1]["id"], token)
            self.assertGreater(row[0]["logit"], row[1]["logit"])
        # The first token is also recorded from the prompt alone.
        first = self.reference["next_token_top_logits"]
        for one, other in zip(top[0], first):
            self.assertEqual(one["id"], other["id"])
            self.assertAlmostEqual(one["logit"], other["logit"], delta=self.reference["logit_tolerance"])

    def test_margin_is_in_the_fixture_and_follows_from_its_basis(self):
        margin, basis = self.reference["rounding_margin"], self.reference["rounding_margin_basis"]
        self.assertGreater(margin, 0.0)
        steps = basis["steps"]
        self.assertEqual(len(steps), len(RECORDED))
        self.assertEqual(margin, 2.0 * max(step["largest_change_all_logits"] for step in steps))
        self.assertEqual(basis["margin_if_only_the_two_strongest_counted"],
                         2.0 * max(step["largest_change_two_strongest"] for step in steps))
        for step, row in zip(steps, self.reference["step_top_logits"]):
            self.assertAlmostEqual(step["gap_float32"], row[0]["logit"] - row[1]["logit"], places=9)
            self.assertGreaterEqual(step["largest_change_all_logits"], step["largest_change_two_strongest"])
            for exact, rounded in zip(row, step["bfloat16_logits"]):
                self.assertLessEqual(abs(rounded - exact["logit"]), step["largest_change_two_strongest"] + 1e-9)
        self.assertEqual(basis["bfloat16_generated_ids"] == RECORDED, basis["bfloat16_same_answer"])
        self.assertEqual(basis["smallest_gap_float32"], min(step["gap_float32"] for step in steps))


if __name__ == "__main__":
    unittest.main()
