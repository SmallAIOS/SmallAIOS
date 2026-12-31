#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Compare the tensors of two GGUF files, and trace them to a safetensors file.

llama.cpp reads GGUF, SmallAIOS reads safetensors. Before a rate of llama.cpp
is set beside ours, this script shows that both read the same weights
(openspec/changes/llm-host-comparison-v1, design decision 2, task 2.1):

    gguf_compare.py OURS.gguf THEIRS.gguf [--safetensors model.safetensors]
                    [--json result.json]

OURS is our conversion of the pinned revision with llama.cpp's converter,
THEIRS the file that somebody else published. Every tensor is compared by
name, data type, shape and the SHA-256 of its bytes. A tensor that is in one
file only is named. Keys of the header that differ are listed too; they are
not tensors and do not decide the result.

With --safetensors each tensor of both GGUF files is also traced to the
safetensors file by its bytes alone, without a table of names. A GGUF tensor
counts as traced when its bytes are

    whole      the bytes of one safetensors tensor,
    first half, second half
               the first or second half of one (the converter cuts some
               matrices in two), or
    widened    as above, after each 32-bit float was narrowed to bfloat16
               without loss (its low 16 bits are zero). The converter stores
               vectors of bfloat16 weights as 32-bit floats; that changes no
               value.
    rows interleaved in blocks of N
               the rows of one safetensors matrix in another order: in each
               block of N rows, the first half and the second half take
               turns (row 0, row N/2, row 1, row N/2+1, ...). llama.cpp's
               converter does this to the query and key matrices, because
               llama.cpp pairs neighbouring rows for the rotary position
               code where the original pairs row i with row i + N/2. No
               other order is accepted. N is found, not given: it is in the
               result and should be the rows of one attention head.

What the trace shows: no weight was changed, left out or made up, in either
GGUF file. What bytes alone cannot show is that each weight stands under the
right name and in the right one of the forms above. For that the trace is
checked against itself: a tensor and its source must carry the same layer
number, and all tensors with the same name but for the layer number must have
sources with the same name and the same form. So one layer that got another
layer's matrix, or one matrix whose rows were left in the original order,
fails. A fault that is the same in every layer of both GGUF files would pass:
that the names and forms are right as a whole rests on OURS being the output
of llama.cpp's own converter. The pairs of names are printed for reading.

The result is printed, and written as JSON with --json. No path, host name or
user name goes into it: files are named by their base name.

Exit status: 0 all tensors equal (and traced the same way in every layer,
with --safetensors), 1 a tensor differs, has no partner, is not traced or is
traced unlike its fellows in other layers, 2 a file cannot be read.

Python 3.10, standard library only. Nothing is written but the --json file.
"""

import argparse
import array
import hashlib
import json
import os
import re
import struct
import sys

FORMAT = 1
ALIGNMENT_KEY = "general.alignment"
DEFAULT_ALIGNMENT = 32
# Bytes per element of the data types that hold plain numbers. A file with a
# quantized type is refused: its size is not elements times a width.
TENSOR_TYPES = {
    0: ("F32", 4), 1: ("F16", 2), 24: ("I8", 1), 25: ("I16", 2), 26: ("I32", 4),
    27: ("I64", 8), 28: ("F64", 8), 30: ("BF16", 2),
}
SCALARS = {
    0: "<B", 1: "<b", 2: "<H", 3: "<h", 4: "<I", 5: "<i", 6: "<f", 7: "<?",
    10: "<Q", 11: "<q", 12: "<d",
}
STRING, ARRAY = 8, 9
SAFETENSORS_WIDTH = {"BF16": 2, "F16": 2, "F32": 4, "F64": 8, "I8": 1, "U8": 1,
                     "I16": 2, "I32": 4, "I64": 8, "BOOL": 1}
HEADER_MAX = 1 << 30
BLOCK = 1 << 20


class Unreadable(Exception):
    """The file is not what the script can read."""


class Reader:
    def __init__(self, handle, size):
        self.handle = handle
        self.size = size

    def take(self, count):
        if count < 0 or self.handle.tell() + count > self.size:
            raise Unreadable("the header ends before its contents do")
        data = self.handle.read(count)
        if len(data) != count:
            raise Unreadable("the file is shorter than its header says")
        return data

    def number(self, code):
        (value,) = struct.unpack(code, self.take(struct.calcsize(code)))
        return value

    def string(self):
        length = self.number("<Q")
        if length > HEADER_MAX:
            raise Unreadable("a string in the header is longer than 1 GiB")
        return self.take(length)

    def value(self, kind, digest):
        """Read one header value into `digest`; return it if it is a scalar or string."""
        if kind in SCALARS:
            raw = self.take(struct.calcsize(SCALARS[kind]))
            digest.update(raw)
            return struct.unpack(SCALARS[kind], raw)[0]
        if kind == STRING:
            raw = self.string()
            digest.update(struct.pack("<Q", len(raw)) + raw)
            return raw.decode("utf-8", "replace")
        if kind == ARRAY:
            item_kind = self.number("<I")
            count = self.number("<Q")
            digest.update(struct.pack("<IQ", item_kind, count))
            if item_kind == ARRAY:
                raise Unreadable("an array of arrays in the header")
            for _ in range(count):
                self.value(item_kind, digest)
            return None
        raise Unreadable(f"header value of unknown kind {kind}")


def hash_range(handle, offset, length, also=None):
    """SHA-256 of `length` bytes at `offset`; `also` gets the same blocks."""
    digest = hashlib.sha256()
    handle.seek(offset)
    left = length
    while left:
        block = handle.read(min(BLOCK, left))
        if not block:
            raise Unreadable("the file ends inside a tensor")
        digest.update(block)
        if also is not None:
            also(block)
        left -= len(block)
    return digest.hexdigest()


def read_gguf(path):
    """Header keys and tensors of a GGUF file, each tensor with the SHA-256 of its bytes."""
    size = os.path.getsize(path)
    with open(path, "rb") as handle:
        reader = Reader(handle, size)
        if reader.take(4) != b"GGUF":
            raise Unreadable("not a GGUF file")
        version = reader.number("<I")
        if version not in (2, 3):
            raise Unreadable(f"GGUF version {version}; this script reads 2 and 3")
        tensor_count = reader.number("<Q")
        key_count = reader.number("<Q")
        keys = {}
        alignment = DEFAULT_ALIGNMENT
        for _ in range(key_count):
            key = reader.string().decode("utf-8", "replace")
            kind = reader.number("<I")
            digest = hashlib.sha256(struct.pack("<I", kind))
            value = reader.value(kind, digest)
            if key in keys:
                raise Unreadable(f"header key {key!r} is there twice")
            keys[key] = {"sha256": digest.hexdigest()}
            if value is not None and (not isinstance(value, str) or len(value) <= 80):
                keys[key]["value"] = value
            if key == ALIGNMENT_KEY:
                alignment = value
        if not isinstance(alignment, int) or alignment <= 0:
            raise Unreadable("the header's alignment is no positive number")
        found = []
        for _ in range(tensor_count):
            name = reader.string().decode("utf-8", "replace")
            dims = [reader.number("<Q") for _ in range(reader.number("<I"))]
            kind = reader.number("<I")
            offset = reader.number("<Q")
            if kind not in TENSOR_TYPES:
                raise Unreadable(f"tensor {name!r} has data type {kind}, which is no plain number type")
            dtype, width = TENSOR_TYPES[kind]
            elements = 1
            for dim in dims:
                elements *= dim
            found.append((name, dtype, dims, offset, elements * width))
        start = handle.tell()
        start += (alignment - start % alignment) % alignment
        tensors = {}
        ends = []
        for name, dtype, dims, offset, length in found:
            if name in tensors:
                raise Unreadable(f"tensor {name!r} is there twice")
            if offset % alignment or start + offset + length > size:
                raise Unreadable(f"tensor {name!r} lies outside the file or off its alignment")
            ends.append((offset, offset + length, name))
            tensors[name] = {"dtype": dtype, "dims": dims, "bytes": length,
                             "offset": start + offset}
        ends.sort()
        for (_, end, name), (begin, _, other) in zip(ends, ends[1:]):
            if begin < end:
                raise Unreadable(f"tensors {name!r} and {other!r} overlap")
        for tensor in tensors.values():
            tensor["sha256"] = hash_range(handle, tensor["offset"], tensor["bytes"])
    return {"version": version, "keys": keys, "tensors": tensors}


def read_safetensors(path):
    """Tensors of a safetensors file with the SHA-256 of each one and of its two halves."""
    size = os.path.getsize(path)
    with open(path, "rb") as handle:
        head = handle.read(8)
        if len(head) != 8:
            raise Unreadable("not a safetensors file")
        (length,) = struct.unpack("<Q", head)
        if length > min(size - 8, HEADER_MAX):
            raise Unreadable("the safetensors header is longer than the file")
        try:
            header = json.loads(handle.read(length))
        except ValueError as error:
            raise Unreadable(f"the safetensors header is no JSON: {error}") from None
        if not isinstance(header, dict):
            raise Unreadable("the safetensors header is no table")
        header.pop("__metadata__", None)
        tensors = {}
        for name, entry in sorted(header.items()):
            try:
                dtype, shape = entry["dtype"], list(entry["shape"])
                begin, end = entry["data_offsets"]
                width = SAFETENSORS_WIDTH[dtype]
            except (KeyError, TypeError, ValueError):
                raise Unreadable(f"safetensors tensor {name!r} has no usable entry") from None
            elements = 1
            for dim in shape:
                elements *= dim
            if end - begin != elements * width or begin < 0 or 8 + length + end > size:
                raise Unreadable(f"safetensors tensor {name!r} does not fit its shape or the file")
            offset = 8 + length + begin
            tensor = {"dtype": dtype, "shape": shape, "bytes": end - begin, "offset": offset,
                      "sha256": hash_range(handle, offset, end - begin)}
            # A half is a half of the rows: only for an even first dimension.
            if shape and shape[0] % 2 == 0 and end > begin:
                half = (end - begin) // 2
                tensor["halves"] = [hash_range(handle, offset, half),
                                    hash_range(handle, offset + half, half)]
            tensors[name] = tensor
    return tensors


def narrowed(handle, tensor):
    """SHA-256 of an F32 tensor's bytes as bfloat16, or None if that would lose bits."""
    handle.seek(tensor["offset"])
    digest = hashlib.sha256()
    left = tensor["bytes"]
    while left:
        raw = handle.read(min(BLOCK, left))
        if not raw or len(raw) % 4:
            raise Unreadable("the file ends inside a tensor")
        left -= len(raw)
        words = array.array("I")
        if words.itemsize != 4:
            raise Unreadable("this Python has no 32-bit array type")
        words.frombytes(raw)
        if sys.byteorder == "big":
            words.byteswap()
        if any(word & 0xFFFF for word in words):
            return None
        halves = array.array("H", (word >> 16 for word in words))
        if sys.byteorder == "big":
            halves.byteswap()
        digest.update(halves.tobytes())
    return digest.hexdigest()


def row_hashes(handle, offset, rows, row_bytes):
    handle.seek(offset)
    found = []
    for _ in range(rows):
        row = handle.read(row_bytes)
        if len(row) != row_bytes:
            raise Unreadable("the file ends inside a tensor")
        found.append(hashlib.sha256(row).digest())
    return found


def interleaved(rows, block):
    """The order in which the converter's row exchange puts `rows` row numbers."""
    half = block // 2
    return [start + part * half + i
            for start in range(0, rows, block) for i in range(half) for part in (0, 1)]


def trace_rows(handle, tensor, safetensors, free, source_handle, cache):
    """A free safetensors matrix whose rows `tensor` holds interleaved, and the block size."""
    if len(tensor["dims"]) != 2 or tensor["dtype"] != "BF16":
        return None
    row_bytes, rows = tensor["dims"][0] * 2, tensor["dims"][1]
    mine = None
    for name in free:
        source = safetensors[name]
        if source["dtype"] != "BF16" or source["shape"] != [rows, tensor["dims"][0]]:
            continue
        if mine is None:
            mine = row_hashes(handle, tensor["offset"], rows, row_bytes)
        if name not in cache:
            cache[name] = row_hashes(source_handle, source["offset"], rows, row_bytes)
        theirs = cache[name]
        if sorted(mine) != sorted(theirs):
            continue
        for block in range(2, rows + 1, 2):
            if rows % block == 0 and mine == [theirs[i] for i in interleaved(rows, block)]:
                return name, block
    return None


def trace(path, gguf, safetensors, safetensors_path):
    """Find for each GGUF tensor the safetensors bytes it holds.

    Returns (rows, untraced, unused): rows name the source of each tensor,
    untraced are GGUF tensors without one, unused are safetensors tensors, or
    halves of them, that no GGUF tensor holds.
    """
    sources = {}
    for name, tensor in safetensors.items():
        sources.setdefault((tensor["sha256"], tensor["bytes"]), []).append((name, "whole"))
        for part, digest in zip(("first half", "second half"), tensor.get("halves", [])):
            sources.setdefault((digest, tensor["bytes"] // 2), []).append((name, part))
    rows, untraced, used = {}, [], {}
    with open(path, "rb") as handle:
        for name, tensor in gguf["tensors"].items():
            candidates = [(tensor["sha256"], tensor["bytes"], "")]
            if tensor["dtype"] == "F32":
                digest = narrowed(handle, tensor)
                if digest:
                    candidates.append((digest, tensor["bytes"] // 2, ", widened"))
            for digest, length, how in candidates:
                # Two safetensors tensors with the same bytes: take one that is free.
                free = [s for s in sources.get((digest, length), []) if s not in used]
                if not free:
                    continue
                # And of those, first one of this tensor's own layer.
                free.sort(key=lambda s: layer_pattern(s[0])[0] != layer_pattern(name)[0])
                source, part = free[0]
                dtype = safetensors[source]["dtype"]
                if (how and dtype != "BF16") or (not how and dtype != tensor["dtype"]):
                    continue
                shape = list(safetensors[source]["shape"])
                if part != "whole":
                    shape[0] //= 2
                if list(reversed(tensor["dims"])) != shape:
                    continue
                used[(source, part)] = name
                rows[name] = {"safetensors": source, "part": part + how}
                break
            else:
                untraced.append(name)
        # What is left may be a matrix with its rows in the converter's other order.
        cache = {}
        with open(safetensors_path, "rb") as source_handle:
            for name in list(untraced):
                free = [s for s in safetensors if not any(source == s for source, _ in used)]
                found = trace_rows(handle, gguf["tensors"][name], safetensors, free, source_handle, cache)
                if found:
                    source, block = found
                    used[(source, "whole")] = name
                    rows[name] = {"safetensors": source,
                                  "part": f"rows interleaved in blocks of {block}"}
                    untraced.remove(name)
    unused = []
    for name, tensor in safetensors.items():
        parts = [part for (source, part) in used if source == name]
        if "whole" in parts and len(parts) == 1:
            continue
        if sorted(parts) == ["first half", "second half"]:
            continue
        unused.append(name if not parts else f"{name} (only its {parts[0]} is used)")
    return rows, untraced, unused


def layer_pattern(name):
    """(layer number or None, the name with that number replaced by N)."""
    found = re.search(r"[0-9]+", name)
    if not found:
        return None, name
    return int(found.group()), name[:found.start()] + "N" + name[found.end():]


def name_patterns(rows):
    """Check the trace against itself; return (patterns, faults).

    `rows` is trace's table. A pattern is a tensor's name without its layer
    number, with the pattern of its source and the form it was found in.
    Faults: a tensor whose source has another layer number, and a pattern of
    GGUF names that has more than one source pattern or form.
    """
    patterns, faults = {}, []
    for name, row in rows.items():
        layer, pattern = layer_pattern(name)
        source_layer, source_pattern = layer_pattern(row["safetensors"])
        if layer != source_layer:
            faults.append(f"{name} holds the bytes of {row['safetensors']}: another layer")
        patterns.setdefault(pattern, {}).setdefault((source_pattern, row["part"]), []).append(name)
    table = []
    for pattern, found in sorted(patterns.items()):
        usual = max(found.values(), key=len)
        for (source_pattern, part), names in sorted(found.items()):
            table.append({"gguf": pattern, "safetensors": source_pattern, "part": part,
                          "tensors": len(names)})
            if names is not usual:
                for name in names:
                    faults.append(f"{name} is traced to {source_pattern}, {part}: "
                                  f"unlike {len(usual)} other(s) named {pattern}")
        if len(found) > 1 and sum(len(names) == len(usual) for names in found.values()) > 1:
            # No majority: name the rest too, none of them is known to be right.
            for name in usual:
                faults.append(f"{name} is traced unlike others named {pattern}")
    return table, sorted(faults)


def compare(ours, theirs):
    """Compare two results of read_gguf tensor by tensor."""
    names_ours, names_theirs = set(ours["tensors"]), set(theirs["tensors"])
    differing = []
    for name in sorted(names_ours & names_theirs):
        a, b = ours["tensors"][name], theirs["tensors"][name]
        what = [word for word, key in (("data type", "dtype"), ("shape", "dims"), ("bytes", "sha256"))
                if a[key] != b[key]]
        if what:
            differing.append({"name": name, "differs_in": what,
                              "ours": {k: a[k] for k in ("dtype", "dims", "sha256")},
                              "theirs": {k: b[k] for k in ("dtype", "dims", "sha256")}})
    keys = []
    for key in sorted(set(ours["keys"]) | set(theirs["keys"])):
        a, b = ours["keys"].get(key), theirs["keys"].get(key)
        if a is None or b is None or a["sha256"] != b["sha256"]:
            entry = {"key": key}
            for side, found in (("ours", a), ("theirs", b)):
                entry[side] = "absent" if found is None else found.get("value", "sha256:" + found["sha256"])
            keys.append(entry)
    return {
        "tensors_ours": len(names_ours),
        "tensors_theirs": len(names_theirs),
        "tensors_compared": len(names_ours & names_theirs),
        "tensors_equal": len(names_ours & names_theirs) - len(differing),
        "tensors_differing": differing,
        "only_in_ours": sorted(names_ours - names_theirs),
        "only_in_theirs": sorted(names_theirs - names_ours),
        "header_keys_differing": keys,
    }


def file_entry(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for block in iter(lambda: handle.read(BLOCK), b""):
            digest.update(block)
    return {"name": os.path.basename(path), "bytes": os.path.getsize(path), "sha256": digest.hexdigest()}


def run(ours_path, theirs_path, safetensors_path=None):
    ours, theirs = read_gguf(ours_path), read_gguf(theirs_path)
    result = {"format": FORMAT, "ours": file_entry(ours_path), "theirs": file_entry(theirs_path)}
    result.update(compare(ours, theirs))
    same = (not result["tensors_differing"] and not result["only_in_ours"]
            and not result["only_in_theirs"])
    if safetensors_path:
        safetensors = read_safetensors(safetensors_path)
        result["safetensors"] = file_entry(safetensors_path)
        result["safetensors"]["tensors"] = len(safetensors)
        for side, path, gguf in (("ours", ours_path, ours), ("theirs", theirs_path, theirs)):
            rows, untraced, unused = trace(path, gguf, safetensors, safetensors_path)
            kinds = {}
            for row in rows.values():
                kinds[row["part"]] = kinds.get(row["part"], 0) + 1
            patterns, faults = name_patterns(rows)
            result[f"traced_{side}"] = {
                "tensors_traced": len(rows), "by_kind": dict(sorted(kinds.items())),
                "not_traced": untraced, "safetensors_not_used": unused,
                "name_patterns": patterns, "traced_unlike_other_layers": faults,
            }
            if side == "theirs":
                result["tensors"] = {
                    name: {"dtype": t["dtype"], "dims": t["dims"], "sha256": t["sha256"],
                           **rows.get(name, {})}
                    for name, t in gguf["tensors"].items()}
            same = same and not untraced and not unused and not faults
    else:
        result["tensors"] = {name: {"dtype": t["dtype"], "dims": t["dims"], "sha256": t["sha256"]}
                             for name, t in theirs["tensors"].items()}
    result["same_weights"] = same
    return result


def some(label, names, most=8):
    """Lines for a list that may be long: the first `most`, and how many more."""
    lines = [f"  {label}: {name}" for name in names[:most]]
    if len(names) > most:
        lines.append(f"  {label}: {len(names) - most} more, all in the --json file")
    return lines


def report(result):
    lines = [
        f"ours:   {result['ours']['name']}, {result['ours']['bytes']} bytes, {result['tensors_ours']} tensors",
        f"theirs: {result['theirs']['name']}, {result['theirs']['bytes']} bytes, {result['tensors_theirs']} tensors",
        f"compared by name, data type, shape and SHA-256 of the bytes: {result['tensors_compared']}",
        f"equal: {result['tensors_equal']}, differing: {len(result['tensors_differing'])}",
        f"only in ours: {len(result['only_in_ours'])}, only in theirs: {len(result['only_in_theirs'])}",
    ]
    lines += some("differs", [f"{entry['name']} in {', '.join(entry['differs_in'])}"
                              for entry in result["tensors_differing"]])
    lines += some("only in ours", result["only_in_ours"])
    lines += some("only in theirs", result["only_in_theirs"])
    lines.append(f"header keys that differ (no tensors): {len(result['header_keys_differing'])}")
    for entry in result["header_keys_differing"]:
        lines.append(f"  {entry['key']}: ours {entry['ours']!r}, theirs {entry['theirs']!r}")
    if "safetensors" in result:
        lines.append(f"safetensors: {result['safetensors']['name']}, {result['safetensors']['tensors']} tensors")
        for side in ("ours", "theirs"):
            traced = result[f"traced_{side}"]
            kinds = ", ".join(f"{count} {kind}" for kind, count in traced["by_kind"].items())
            lines.append(f"{side} traced to safetensors bytes: {traced['tensors_traced']} ({kinds})")
            lines += some("not traced", traced["not_traced"])
            lines += some("safetensors tensor not used", traced["safetensors_not_used"])
            lines += some("traced unlike other layers", traced["traced_unlike_other_layers"])
        lines.append("names, theirs (N is the layer number):")
        for row in result["traced_theirs"]["name_patterns"]:
            lines.append(f"  {row['tensors']:3} {row['gguf']} <- {row['safetensors']}, {row['part']}")
    lines.append("RESULT: the same weights" if result["same_weights"] else "RESULT: NOT the same weights")
    return "\n".join(lines)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("ours", help="our conversion of the pinned revision")
    parser.add_argument("theirs", help="the published GGUF file")
    parser.add_argument("--safetensors", help="model.safetensors of the pinned revision")
    parser.add_argument("--json", help="write the result to this file")
    args = parser.parse_args(argv)
    try:
        result = run(args.ours, args.theirs, args.safetensors)
    except (OSError, Unreadable, struct.error, MemoryError, OverflowError) as error:
        print(f"gguf_compare: {error}", file=sys.stderr)
        return 2
    print(report(result))
    if args.json:
        with open(args.json, "w", encoding="utf-8") as handle:
            handle.write(json.dumps(result, indent=1) + "\n")
    return 0 if result["same_weights"] else 1


if __name__ == "__main__":
    sys.exit(main())
