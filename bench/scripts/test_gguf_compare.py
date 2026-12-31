#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Tests for gguf_compare.py with small made-up files: no model is needed.

    python3 bench/scripts/test_gguf_compare.py
"""

import contextlib
import importlib.util
import io
import json
import pathlib
import struct
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
HERE = pathlib.Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("gguf_compare", HERE / "gguf_compare.py")
gguf_compare = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gguf_compare)

F32, BF16, Q4_K = 0, 30, 12
STRING, U32, ARRAY = 8, 4, 9


def text(value):
    raw = value.encode()
    return struct.pack("<Q", len(raw)) + raw


def gguf(tensors, keys=None, alignment=32, version=3, cut=0):
    """A GGUF file: tensors are (name, type, dims, bytes); keys are (name, kind, packed value)."""
    keys = list(keys or [("general.architecture", STRING, text("made-up"))])
    out = b"GGUF" + struct.pack("<IQQ", version, len(tensors), len(keys))
    for name, kind, value in keys:
        out += text(name) + struct.pack("<I", kind) + value
    data = b""
    for name, kind, dims, raw in tensors:
        data += b"\0" * (-len(data) % alignment)
        out += text(name) + struct.pack("<I", len(dims)) + struct.pack(f"<{len(dims)}Q", *dims)
        out += struct.pack("<IQ", kind, len(data))
        data += raw
    out += b"\0" * (-len(out) % alignment) + data
    return out[:len(out) - cut]


def safetensors(tensors):
    """A safetensors file: tensors are (name, dtype, shape, bytes)."""
    header, data = {"__metadata__": {"format": "pt"}}, b""
    for name, dtype, shape, raw in tensors:
        header[name] = {"dtype": dtype, "shape": shape, "data_offsets": [len(data), len(data) + len(raw)]}
        data += raw
    head = json.dumps(header).encode()
    return struct.pack("<Q", len(head)) + head + data


def bf16(*values):
    return struct.pack(f"<{len(values)}H", *values)


def widened(raw):
    return b"".join(struct.pack("<I", value << 16) for (value,) in struct.iter_unpack("<H", raw))


def rows_interleaved(raw, rows, block):
    width = len(raw) // rows
    parts = [raw[i * width:(i + 1) * width] for i in range(rows)]
    return b"".join(parts[i] for i in gguf_compare.interleaved(rows, block))


# A made-up model: an embedding, a vector, a matrix that the converter cuts in
# two, and a query matrix of 8 rows whose rows it puts in another order.
EMBED = bf16(*range(100, 112))                 # 4 x 3
NORM = bf16(0x3F80, 0x3F81, 0x4000)            # 3
MERGED = bf16(*range(200, 212))                # 4 x 3: two halves of 2 x 3
QUERY = bf16(*range(300, 324))                 # 8 x 3: two heads of 4 rows
SOURCE = [
    ("model.embed.weight", "BF16", [4, 3], EMBED),
    ("model.norm.weight", "BF16", [3], NORM),
    ("model.layers.0.mlp.input.weight", "BF16", [4, 3], MERGED),
    ("model.layers.0.attn.q.weight", "BF16", [8, 3], QUERY),
]
CONVERTED = [
    ("token_embd.weight", BF16, [3, 4], EMBED),
    ("output_norm.weight", F32, [3], widened(NORM)),
    ("blk.0.ffn_gate.weight", BF16, [3, 2], MERGED[:12]),
    ("blk.0.ffn_up.weight", BF16, [3, 2], MERGED[12:]),
    ("blk.0.attn_q.weight", BF16, [3, 8], rows_interleaved(QUERY, 8, 4)),
]


def changed(tensors, name, **new):
    out = []
    for entry in tensors:
        if entry[0] == name:
            fields = dict(zip(("name", "kind", "dims", "raw"), entry))
            fields.update(new)
            entry = (fields["name"], fields["kind"], fields["dims"], fields["raw"])
        out.append(entry)
    return out


class Compare(unittest.TestCase):
    def setUp(self):
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)
        self.path = pathlib.Path(self.folder.name)

    def write(self, name, data):
        (self.path / name).write_bytes(data)
        return str(self.path / name)

    def run_script(self, ours, theirs, source=None):
        """Run the script's main; return (exit status, printed text, JSON result)."""
        args = [self.write("ours.gguf", ours), self.write("theirs.gguf", theirs),
                "--json", str(self.path / "result.json")]
        if source is not None:
            args += ["--safetensors", self.write("model.safetensors", source)]
        (self.path / "result.json").unlink(missing_ok=True)
        printed, errors = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(printed), contextlib.redirect_stderr(errors):
            status = gguf_compare.main(args)
        result = None
        if (self.path / "result.json").exists():
            result = json.loads((self.path / "result.json").read_text())
        return status, printed.getvalue() + errors.getvalue(), result

    def test_equal_files_with_another_header(self):
        theirs = gguf(CONVERTED, keys=[("general.architecture", STRING, text("made-up")),
                                       ("general.license", STRING, text("apache-2.0")),
                                       ("general.tags", ARRAY, struct.pack("<IQ", STRING, 1) + text("x"))])
        status, printed, result = self.run_script(gguf(CONVERTED), theirs)
        self.assertEqual(status, 0, printed)
        self.assertEqual((result["tensors_compared"], result["tensors_equal"]), (5, 5))
        self.assertEqual([k["key"] for k in result["header_keys_differing"]],
                         ["general.license", "general.tags"])
        self.assertEqual(result["header_keys_differing"][0]["ours"], "absent")
        self.assertIn("RESULT: the same weights", printed)
        self.assertEqual(len(result["tensors"]), 5)

    def test_same_tensors_in_another_order_and_alignment(self):
        status, printed, _ = self.run_script(gguf(CONVERTED), gguf(CONVERTED[::-1], alignment=64, keys=[
            ("general.alignment", U32, struct.pack("<I", 64))]))
        self.assertEqual(status, 0, printed)

    def test_one_bit_differs(self):
        raw = bytearray(EMBED)
        raw[5] ^= 1
        status, printed, result = self.run_script(gguf(CONVERTED),
                                                  gguf(changed(CONVERTED, "token_embd.weight", raw=bytes(raw))))
        self.assertEqual(status, 1)
        self.assertEqual([(d["name"], d["differs_in"]) for d in result["tensors_differing"]],
                         [("token_embd.weight", ["bytes"])])
        self.assertEqual(result["tensors_equal"], 4)
        self.assertIn("RESULT: NOT the same weights", printed)
        self.assertIn("differs: token_embd.weight in bytes", printed)

    def test_shape_or_type_differs(self):
        status, _, result = self.run_script(gguf(CONVERTED), gguf(changed(CONVERTED, "token_embd.weight", dims=[4, 3])))
        self.assertEqual(status, 1)
        self.assertEqual(result["tensors_differing"][0]["differs_in"], ["shape"])
        other = changed(CONVERTED, "output_norm.weight", kind=BF16, dims=[6])
        status, _, result = self.run_script(gguf(CONVERTED), gguf(other))
        self.assertEqual(status, 1)
        self.assertEqual(result["tensors_differing"][0]["differs_in"], ["data type", "shape"])

    def test_tensor_without_a_partner(self):
        status, printed, result = self.run_script(
            gguf(CONVERTED[:-1]), gguf(CONVERTED[1:] + [("tok.weight", BF16, [3, 4], EMBED)]))
        self.assertEqual(status, 1)
        self.assertEqual(result["only_in_ours"], ["token_embd.weight"])
        self.assertEqual(result["only_in_theirs"], ["blk.0.attn_q.weight", "tok.weight"])
        self.assertIn("only in ours: token_embd.weight", printed)

    def test_traced_to_safetensors(self):
        status, printed, result = self.run_script(gguf(CONVERTED), gguf(CONVERTED), safetensors(SOURCE))
        self.assertEqual(status, 0, printed)
        for side in ("traced_ours", "traced_theirs"):
            self.assertEqual(result[side]["tensors_traced"], 5)
            self.assertEqual(result[side]["by_kind"], {
                "first half": 1, "second half": 1, "whole": 1, "whole, widened": 1,
                "rows interleaved in blocks of 4": 1})
            self.assertEqual(result[side]["not_traced"], [])
            self.assertEqual(result[side]["safetensors_not_used"], [])
        self.assertEqual(result["tensors"]["blk.0.ffn_up.weight"]["safetensors"], "model.layers.0.mlp.input.weight")
        self.assertEqual(result["tensors"]["blk.0.attn_q.weight"]["safetensors"], "model.layers.0.attn.q.weight")
        self.assertEqual(result["safetensors"]["tensors"], 4)

    def test_both_files_wrong_in_the_same_way(self):
        # The two GGUF files agree, and both differ from the safetensors file.
        raw = bytearray(EMBED)
        raw[0] ^= 0x80
        both = gguf(changed(CONVERTED, "token_embd.weight", raw=bytes(raw)))
        status, printed, result = self.run_script(both, both, safetensors(SOURCE))
        self.assertEqual(status, 1)
        self.assertEqual(result["tensors_equal"], 5)
        self.assertEqual(result["traced_theirs"]["not_traced"], ["token_embd.weight"])
        self.assertEqual(result["traced_theirs"]["safetensors_not_used"], ["model.embed.weight"])
        self.assertIn("RESULT: NOT the same weights", printed)

    def test_widening_that_lost_or_added_bits_is_not_traced(self):
        raw = bytearray(widened(NORM))
        raw[0] = 1                    # low 16 bits are not zero: no bfloat16 value
        both = gguf(changed(CONVERTED, "output_norm.weight", raw=bytes(raw)))
        status, _, result = self.run_script(both, both, safetensors(SOURCE))
        self.assertEqual(status, 1)
        self.assertEqual(result["traced_ours"]["not_traced"], ["output_norm.weight"])

    def test_rows_in_any_other_order_are_not_traced(self):
        width = len(QUERY) // 8
        rows = [QUERY[i * width:(i + 1) * width] for i in range(8)]
        for order in ([7, 6, 5, 4, 3, 2, 1, 0], [1, 0, 2, 3, 4, 5, 6, 7], [0, 2, 1, 3, 4, 5, 6, 7]):
            both = gguf(changed(CONVERTED, "blk.0.attn_q.weight", raw=b"".join(rows[i] for i in order)))
            status, _, result = self.run_script(both, both, safetensors(SOURCE))
            self.assertEqual(status, 1, order)
            self.assertEqual(result["traced_ours"]["not_traced"], ["blk.0.attn_q.weight"])
        # One head of 8 rows is another exchange than two heads of 4: it is named as such.
        both = gguf(changed(CONVERTED, "blk.0.attn_q.weight", raw=rows_interleaved(QUERY, 8, 8)))
        status, _, result = self.run_script(both, both, safetensors(SOURCE))
        self.assertEqual(status, 0)
        self.assertEqual(result["tensors"]["blk.0.attn_q.weight"]["part"], "rows interleaved in blocks of 8")

    def test_half_alone_or_tensor_left_out(self):
        both = gguf(CONVERTED[:3] + CONVERTED[4:])       # ffn_up is missing
        status, printed, result = self.run_script(both, both, safetensors(SOURCE))
        self.assertEqual(status, 1)
        self.assertEqual(result["traced_ours"]["safetensors_not_used"],
                         ["model.layers.0.mlp.input.weight (only its first half is used)"])
        both = gguf(CONVERTED[1:])
        status, _, result = self.run_script(both, both, safetensors(SOURCE))
        self.assertEqual(status, 1)
        self.assertEqual(result["traced_ours"]["safetensors_not_used"], ["model.embed.weight"])

    def test_two_tensors_with_the_same_bytes(self):
        source = SOURCE + [("model.layers.0.norm.weight", "BF16", [3], NORM)]
        both = gguf(CONVERTED + [("blk.0.attn_norm.weight", F32, [3], widened(NORM))])
        status, printed, result = self.run_script(both, both, safetensors(source))
        self.assertEqual(status, 0, printed)
        self.assertEqual(result["traced_ours"]["tensors_traced"], 6)
        # And one GGUF tensor cannot stand for two safetensors tensors.
        status, _, result = self.run_script(gguf(CONVERTED), gguf(CONVERTED), safetensors(source))
        self.assertEqual(status, 1)
        self.assertEqual(len(result["traced_ours"]["safetensors_not_used"]), 1)

    def layers(self, count):
        """A made-up model of `count` layers: (safetensors tensors, GGUF tensors)."""
        source, converted = list(SOURCE[:2]), list(CONVERTED[:2])
        for layer in range(count):
            query = bf16(*range(1000 * (layer + 1), 1000 * (layer + 1) + 24))
            value = bf16(*range(1000 * (layer + 1) + 500, 1000 * (layer + 1) + 524))
            source += [(f"model.layers.{layer}.attn.q.weight", "BF16", [8, 3], query),
                       (f"model.layers.{layer}.attn.v.weight", "BF16", [8, 3], value),
                       (f"model.layers.{layer}.norm.weight", "BF16", [3], NORM)]
            converted += [(f"blk.{layer}.attn_q.weight", BF16, [3, 8], rows_interleaved(query, 8, 4)),
                          (f"blk.{layer}.attn_v.weight", BF16, [3, 8], value),
                          (f"blk.{layer}.attn_norm.weight", F32, [3], widened(NORM))]
        return source, converted

    def raw_of(self, tensors, name):
        return next(entry[3] for entry in tensors if entry[0] == name)

    def test_layers_are_traced_alike_and_by_their_number(self):
        # The norm vectors of all layers, and the last norm, have the same bytes.
        source, converted = self.layers(3)
        both = gguf(converted[::-1])
        status, printed, result = self.run_script(both, both, safetensors(source))
        self.assertEqual(status, 0, printed)
        traced = result["traced_theirs"]
        self.assertEqual(traced["traced_unlike_other_layers"], [])
        self.assertEqual(traced["name_patterns"], [
            {"gguf": "blk.N.attn_norm.weight", "safetensors": "model.layers.N.norm.weight",
             "part": "whole, widened", "tensors": 3},
            {"gguf": "blk.N.attn_q.weight", "safetensors": "model.layers.N.attn.q.weight",
             "part": "rows interleaved in blocks of 4", "tensors": 3},
            {"gguf": "blk.N.attn_v.weight", "safetensors": "model.layers.N.attn.v.weight",
             "part": "whole", "tensors": 3},
            {"gguf": "output_norm.weight", "safetensors": "model.norm.weight",
             "part": "whole, widened", "tensors": 1},
            {"gguf": "token_embd.weight", "safetensors": "model.embed.weight", "part": "whole", "tensors": 1}])
        self.assertIn("  3 blk.N.attn_q.weight <- model.layers.N.attn.q.weight, rows interleaved in blocks of 4",
                      printed)

    def test_matrix_of_another_layer_fails_in_both_files(self):
        # Every byte of the safetensors file is there, under the wrong name.
        source, converted = self.layers(3)
        one, two = (self.raw_of(converted, f"blk.{layer}.attn_q.weight") for layer in (1, 2))
        both = gguf(changed(changed(converted, "blk.1.attn_q.weight", raw=two), "blk.2.attn_q.weight", raw=one))
        status, printed, result = self.run_script(both, both, safetensors(source))
        self.assertEqual(status, 1, printed)
        self.assertEqual(result["tensors_equal"], 11)
        self.assertEqual(result["traced_ours"]["not_traced"], [])
        self.assertEqual(result["traced_ours"]["safetensors_not_used"], [])
        self.assertEqual(result["traced_ours"]["traced_unlike_other_layers"], [
            "blk.1.attn_q.weight holds the bytes of model.layers.2.attn.q.weight: another layer",
            "blk.2.attn_q.weight holds the bytes of model.layers.1.attn.q.weight: another layer"])
        self.assertIn("RESULT: NOT the same weights", printed)

    def test_one_matrix_in_the_original_row_order_fails_in_both_files(self):
        source, converted = self.layers(3)
        query = self.raw_of(source, "model.layers.1.attn.q.weight")
        both = gguf(changed(converted, "blk.1.attn_q.weight", raw=query))
        status, printed, result = self.run_script(both, both, safetensors(source))
        self.assertEqual(status, 1, printed)
        self.assertEqual(result["traced_ours"]["not_traced"], [])
        self.assertEqual(result["traced_ours"]["traced_unlike_other_layers"], [
            "blk.1.attn_q.weight is traced to model.layers.N.attn.q.weight, whole: "
            "unlike 2 other(s) named blk.N.attn_q.weight"])
        # Query and value matrix of one layer under each other's name, each in the other's form.
        value = self.raw_of(source, "model.layers.1.attn.v.weight")
        both = gguf(changed(changed(converted, "blk.1.attn_q.weight", raw=value),
                            "blk.1.attn_v.weight", raw=rows_interleaved(query, 8, 4)))
        status, printed, result = self.run_script(both, both, safetensors(source))
        self.assertEqual(status, 1, printed)
        self.assertEqual(len(result["traced_ours"]["traced_unlike_other_layers"]), 2)
        # With two layers nobody knows which of the two is right: both are named.
        source, converted = self.layers(2)
        query = self.raw_of(source, "model.layers.1.attn.q.weight")
        both = gguf(changed(converted, "blk.1.attn_q.weight", raw=query))
        status, printed, result = self.run_script(both, both, safetensors(source))
        self.assertEqual(status, 1, printed)
        self.assertEqual(len(result["traced_ours"]["traced_unlike_other_layers"]), 2)

    def test_files_that_cannot_be_read(self):
        good = gguf(CONVERTED)
        cases = {
            "not a GGUF file": b"GGML" + good[4:],
            "GGUF version 1": gguf(CONVERTED, version=1),
            "ends before": good[:40],
            "outside the file": gguf(CONVERTED, cut=8),
            "no plain number type": gguf(changed(CONVERTED, "token_embd.weight", kind=Q4_K)),
            "there twice": gguf(CONVERTED + [CONVERTED[0]]),
            "unknown kind": gguf(CONVERTED, keys=[("x", 99, b"")]),
        }
        for message, bad in cases.items():
            for ours, theirs in ((bad, good), (good, bad)):
                status, printed, result = self.run_script(ours, theirs)
                self.assertEqual(status, 2, message)
                self.assertIn(message, printed)
                self.assertIsNone(result, message)
        status, printed, _ = self.run_script(good, good, b"\xff" * 8 + b"{}")
        self.assertEqual(status, 2)
        self.assertIn("safetensors header", printed)
        bad_fit = safetensors(SOURCE[:1] + [("model.norm.weight", "BF16", [4], NORM)])
        status, printed, _ = self.run_script(good, good, bad_fit)
        self.assertEqual(status, 2)
        self.assertIn("does not fit its shape", printed)

    def test_overlapping_tensors_are_refused(self):
        data = bytearray(gguf(CONVERTED))
        # The offset of the last tensor is the 8 bytes before the padded data starts.
        name = text("blk.0.attn_q.weight")
        at = data.index(name) + len(name) + 4 + 16 + 4
        struct.pack_into("<Q", data, at, 0)
        status, printed, _ = self.run_script(bytes(data), gguf(CONVERTED))
        self.assertEqual(status, 2)
        self.assertIn("overlap", printed)

    def test_result_names_no_directory(self):
        status, printed, result = self.run_script(gguf(CONVERTED), gguf(CONVERTED), safetensors(SOURCE))
        self.assertEqual(status, 0)
        for found in (printed, json.dumps(result)):
            self.assertNotIn(self.folder.name, found)
            self.assertNotIn(str(pathlib.Path.home()), found)
        self.assertEqual(result["ours"]["name"], "ours.gguf")
        self.assertEqual(result["theirs"]["bytes"], len(gguf(CONVERTED)))

    def test_long_lists_are_cut_in_print_only(self):
        many = [(f"t{i}.weight", BF16, [1], bf16(i)) for i in range(20)]
        status, printed, result = self.run_script(gguf(many), gguf([]))
        self.assertEqual(status, 1)
        self.assertEqual(len(result["only_in_ours"]), 20)
        self.assertIn("only in ours: 12 more", printed)


if __name__ == "__main__":
    unittest.main()
