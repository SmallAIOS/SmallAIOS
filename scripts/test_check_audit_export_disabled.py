#!/usr/bin/env python3
"""Regression tests for the feature-off CI evidence checker."""

# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

import unittest

from check_audit_export_disabled import check_dependency_tree, check_symbols


TREE = """smallaios-container v0.2.1 (/repo/container)|
smallaios-net v0.2.1 (/repo/net)|default,ipv4,ipv6,quic
smallaios-security v0.2.1 (/repo/security)|default,pqc-hybrid
"""
SYMBOLS = "00000001000132d0 t __ZN19smallaios_container4main17h764a21f06ac40a0cE\n"


class DisabledExportGateTests(unittest.TestCase):
    def test_off_graph_and_binary_are_accepted(self):
        check_dependency_tree(TREE)
        check_symbols(SYMBOLS)

    def test_accidentally_linked_exporter_dependency_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "exporter crate"):
            check_dependency_tree(TREE + "smallaios-audit-export v0.2.1 (/repo/audit-export)|bearer\n")

    def test_feature_unification_enabling_http2_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "HTTP/2"):
            check_dependency_tree(TREE.replace("default,ipv4,ipv6,quic", "default,http2,ipv4,ipv6,quic"))

    def test_container_feature_activation_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "feature is enabled"):
            check_dependency_tree(TREE.replace("(/repo/container)|", "(/repo/container)|audit-export"))

    def test_exporter_and_http2_symbols_are_rejected(self):
        for symbol in ("smallaios_audit_export::immudb::verify_tx",
                       "_ZN19smallaios_container20audit_export_runtime11load_configE",
                       "smallaios_net::http2::frame::build_data"):
            with self.subTest(symbol=symbol), self.assertRaisesRegex(ValueError, "remains linked"):
                check_symbols(SYMBOLS + symbol)

    def test_empty_or_unrelated_evidence_is_rejected(self):
        for tree in ("", "smallaios-net v0.2.1|ipv4\n", "unexpected"):
            with self.subTest(tree=tree), self.assertRaises(ValueError):
                check_dependency_tree(tree)
        for symbols in ("", "00000000 t unrelated_main"):
            with self.subTest(symbols=symbols), self.assertRaises(ValueError):
                check_symbols(symbols)


if __name__ == "__main__":
    unittest.main()
