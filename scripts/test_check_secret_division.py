#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Tests for check_secret_division.py: it must be able to fail."""

import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import check_secret_division as csd  # noqa: E402


def asm(function, body):
    """A file with every expected function, and `body` in `function`."""
    lines = []
    for module, name in csd.EXPECTED + [("ml_kem", "compress")]:
        lines.append("_RNvNtNtCsabc_18smallaios_security6crypto6%s%d%s:" % (module, len(name), name))
        lines.append("\tret")
        if name == function:
            lines.append(body)
    return "\n".join(lines)


class SecretDivision(unittest.TestCase):
    def test_clean_file_passes(self):
        self.assertEqual(csd.check(asm(None, "")), [])

    def test_every_division_is_found(self):
        for body in [
            "\tdivl\t%ecx",
            "\tidivq\t%r8",
            "\tudiv\tw8, w8, w9",
            "\tsdiv\tx0, x1, x2",
            "\tdivuw\ta0, a0, a1",
            "\tremu\ta0, a0, a1",
            "\tcallq\t__udivti3",
        ]:
            errors = csd.check(asm("compress", body))
            self.assertEqual(len(errors), 1, body)
            self.assertIn("compress", errors[0])

    def test_shared_code_counts_for_its_callers(self):
        shared = (
            "\nOUTLINED_FUNCTION_2:\n\tret\n\t.type\tOUTLINED_FUNCTION_3,@function\n"
            "\nOUTLINED_FUNCTION_3:\n\tb\tOUTLINED_FUNCTION_4\n"
            "\nOUTLINED_FUNCTION_4:\n\tudiv\tx8, x8, x9\n"
        )
        self.assertEqual(csd.check(asm(None, "") + shared), [])
        self.assertEqual(csd.check(asm("compress", "\tbl\tOUTLINED_FUNCTION_2") + shared), [])
        errors = csd.check(asm("compress", "\tbl\tOUTLINED_FUNCTION_3") + shared)
        self.assertEqual(len(errors), 1)
        self.assertIn("compress", errors[0])

    def test_other_modules_and_other_instructions_are_not(self):
        text = asm("compress", "\tdivsd\t%xmm0, %xmm1")
        text += "\n_RNvCsabc_18smallaios_security6crypto4sha3permute:\n\tdivq\t%r14\n"
        self.assertEqual(csd.check(text), [])

    def test_file_without_the_functions_fails(self):
        self.assertEqual(len(csd.check("main:\n\tret\n")), len(csd.EXPECTED))


if __name__ == "__main__":
    unittest.main()
