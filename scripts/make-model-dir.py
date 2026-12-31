#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Make the directory `model` for the USB stick of a bare-metal kernel
(OpenSpec orin-baremetal-llm-cpu-v1).

Usage:
  make-model-dir.py <350m|1b|micro> <new directory> [--cache <directory>]
  make-model-dir.py --self-test

Downloads a pinned revision of a public Granite 4.0 model, compares every file
with the checksum its publisher states, and writes what the kernel reads:
config, tokenizer, weights and a SHA256SUMS of these. Weights are split where
FAT32 needs it. The model's licence and its description lie beside them; the
kernel does not read files that SHA256SUMS does not name.

`--cache` keeps the downloads, and uses files that are there already if their
checksum is right. Needs nothing but Python.
"""

import hashlib
import json
import os
import shutil
import struct
import sys
import tempfile
import urllib.request
from pathlib import Path

# FAT32 holds files of less than 4 GiB. Larger ones are split into parts of
# no more than this.
FAT32_LIMIT = 4 * 1024**3 - 1
PART = 3 * 1024**3
PIECE = 16 * 1024 * 1024

TOKENIZER = ("d7e1714703eb97dcef3435aa50eb1de1cf241d62", 7153421)

# Repository, revision, and for each file its checksum and size as published:
# SHA-256 for weights, git's object name (SHA-1) for the others.
MODELS = {
    "350m": (
        "ibm-granite/granite-4.0-350m",
        "bd8a1497065c0d6ba1ef19af6b0d2b14bacf71c2",
        {
            "README.md": ("ac8ee0161b2ec944e75e913b1040609c400b97ab", 33014),
            "config.json": ("2cb1a8bd37fd1aa27ae6a799314e4a9374912691", 1764),
            "tokenizer.json": TOKENIZER,
            "model.safetensors": (
                "21bc1ccaf0eb6a8a503addd93cb7422df71129de0a641a5525e4a665813b6dfc",
                704786224,
            ),
        },
    ),
    "1b": (
        "ibm-granite/granite-4.0-1b",
        "6a7381ba1f54d684ff508d991aeb7dc580157103",
        {
            "README.md": ("93c6b25dd294893221cc4ac683713050f3bd199a", 33206),
            "config.json": ("4da31ce8c7616e1897a1b93422992862ed0320c5", 1969),
            "tokenizer.json": TOKENIZER,
            "model.safetensors": (
                "cc2def9a94efd3a18b21080b053fa64a3f0c329eef357233f0392940179058f4",
                3263538464,
            ),
        },
    ),
    "micro": (
        "ibm-granite/granite-4.0-micro",
        "56111ae135df9c53a78c99028e7bc24035a9e979",
        {
            "README.md": ("a08a5a849ff31c9738e2713bad548f44f38a1453", 34994),
            "config.json": ("0f2b432102efb9a7ab61aa2f4b2248f47ad040a5", 1945),
            "tokenizer.json": TOKENIZER,
            "model-00001-of-00002.safetensors": (
                "131a793b45ddeee8e7c83a77846c350b52316158917ef589c006c4a10f2de952",
                4918145376,
            ),
            "model-00002-of-00002.safetensors": (
                "6b6383a5aca723940d9e4be63fa1575e9c44941e7f5d489b923c0eaeada2c02f",
                1887565800,
            ),
        },
    ),
}


def fail(message):
    sys.exit(f"FAIL: {message}")


def pieces(path):
    with open(path, "rb") as f:
        while piece := f.read(PIECE):
            yield piece


def sha256(path):
    h = hashlib.sha256()
    for piece in pieces(path):
        h.update(piece)
    return h.hexdigest()


def is_right(path, digest, size):
    """Whether a file is the published one."""
    if not path.is_file() or path.stat().st_size != size:
        return False
    if len(digest) == 64:
        return sha256(path) == digest
    h = hashlib.sha1(b"blob %d\0" % size)
    for piece in pieces(path):
        h.update(piece)
    return h.hexdigest() == digest


def fetch(url, path, digest, size):
    if is_right(path, digest, size):
        print(f"  {path.name}: already here")
        return
    print(f"  {path.name}: {size / 1e6:.1f} MB")
    part = path.with_name(path.name + ".part")
    with urllib.request.urlopen(url, timeout=60) as answer, open(part, "wb") as f:
        shutil.copyfileobj(answer, f, PIECE)
    if not is_right(part, digest, size):
        part.unlink()
        fail(f"{path.name} is not the published file: checksum or size differs")
    part.rename(path)


def read_header(path):
    """Tensors of a safetensors file, in the order of their data, and where
    the data starts."""
    with open(path, "rb") as f:
        (length,) = struct.unpack("<Q", f.read(8))
        header = json.loads(f.read(length))
    header.pop("__metadata__", None)
    return sorted(header.items(), key=lambda t: t[1]["data_offsets"]), 8 + length


def split(path, into, prefix, part_size):
    """Copy a safetensors file as several, each up to `part_size` bytes of
    data or one tensor. Returns the file name of each tensor."""
    tensors, start = read_header(path)
    parts, size = [[]], 0
    for name, info in tensors:
        length = info["data_offsets"][1] - info["data_offsets"][0]
        if parts[-1] and size + length > part_size:
            parts.append([])
            size = 0
        parts[-1].append((name, info))
        size += length
    where = {}
    with open(path, "rb") as source:
        for i, part in enumerate(parts, 1):
            target = f"{prefix}-part{i}.safetensors"
            header, offset = {}, 0
            for name, info in part:
                begin, end = info["data_offsets"]
                header[name] = {**info, "data_offsets": [offset, offset + end - begin]}
                offset += end - begin
                where[name] = target
            text = json.dumps(header, separators=(",", ":")).encode()
            text += b" " * (-len(text) % 8)
            with open(into / target, "wb") as f:
                f.write(struct.pack("<Q", len(text)) + text)
                for _, info in part:
                    begin, end = info["data_offsets"]
                    source.seek(start + begin)
                    while begin < end:
                        piece = source.read(min(PIECE, end - begin))
                        if not piece:
                            fail(f"{path.name} ends early")
                        f.write(piece)
                        begin += len(piece)
    return where


def build(files, licence, out, limit=FAT32_LIMIT, part_size=PART):
    """Fill the new directory `out` from checked files."""
    out.mkdir(parents=True)
    weights = sorted(f for f in files if f.name.endswith(".safetensors"))
    listed, where = [], {}
    for f in files:
        if f in weights and f.stat().st_size > limit:
            print(f"  splitting {f.name}")
            parts = split(f, out, f.name.removesuffix(".safetensors"), part_size)
            where.update(parts)
            listed += sorted(set(parts.values()))
            continue
        shutil.copyfile(f, out / f.name)
        if f in weights:
            where.update((name, f.name) for name, _ in read_header(f)[0])
        if f.name != "README.md":
            listed.append(f.name)
    if set(where.values()) != {"model.safetensors"}:
        index = "model.safetensors.index.json"
        (out / index).write_text(json.dumps({"weight_map": where}))
        listed.append(index)
    shutil.copyfile(licence, out / "LICENSE")
    for name in listed:
        if (out / name).stat().st_size > limit:
            fail(f"{name} is too large for FAT32")
    # Small files first, so that a mistake shows before the long reading.
    listed.sort(key=lambda name: (out / name).stat().st_size)
    text = "".join(f"{sha256(out / name)}  {name}\n" for name in listed)
    with open(out / "SHA256SUMS", "w", newline="\n") as f:
        f.write(text)


def self_test():
    with tempfile.TemporaryDirectory() as d:
        d = Path(d)
        # Six tensors of 100 bytes, whose order by name is not that by data.
        names = [f"t{5 - i}" for i in range(6)]
        data = {n: bytes([i]) * 100 for i, n in enumerate(names)}
        header = {
            n: {"dtype": "U8", "shape": [100], "data_offsets": [i * 100, i * 100 + 100]}
            for i, n in enumerate(names)
        }
        text = json.dumps({"__metadata__": {"format": "pt"}, **header}).encode()
        model = d / "model.safetensors"
        model.write_bytes(struct.pack("<Q", len(text)) + text + b"".join(data.values()))
        (d / "README.md").write_text("card")
        licence = d / "licence"
        licence.write_text("terms")
        files = [d / "README.md", model]

        build(files, licence, d / "whole")
        assert sorted(p.name for p in (d / "whole").iterdir()) == [
            "LICENSE", "README.md", "SHA256SUMS", "model.safetensors",
        ]  # fmt: skip
        listed = (d / "whole/SHA256SUMS").read_text()
        assert listed == f"{sha256(model)}  model.safetensors\n"

        build(files, licence, d / "parts", limit=800, part_size=250)
        index = json.loads((d / "parts/model.safetensors.index.json").read_text())
        assert set(index["weight_map"]) == set(names)
        assert len(set(index["weight_map"].values())) == 3
        for name, file in index["weight_map"].items():
            tensors, start = read_header(d / "parts" / file)
            begin, end = dict(tensors)[name]["data_offsets"]
            content = (d / "parts" / file).read_bytes()[start:]
            assert start % 8 == 0 and content[begin:end] == data[name], name
        for line in (d / "parts/SHA256SUMS").read_text().splitlines():
            digest, name = line.split("  ")
            assert sha256(d / "parts" / name) == digest

        # A wrong checksum, for both kinds, and a wrong size.
        url = model.as_uri()
        blob = hashlib.sha1(b"blob %d\0" % len(model.read_bytes()) + model.read_bytes())
        size = model.stat().st_size
        got = d / "got"
        for digest, length in [(sha256(licence), size), ("0" * 40, size), (sha256(model), size + 1)]:
            try:
                fetch(url, got, digest, length)
            except SystemExit as e:
                assert "is not the published file" in str(e)
            else:
                raise AssertionError("a wrong checksum passed")
            assert not got.exists() and not (d / "got.part").exists()
        for digest in [sha256(model), blob.hexdigest()]:
            fetch(url, got, digest, size)
            assert got.read_bytes() == model.read_bytes()
            got.unlink()
    print("PASS: make-model-dir self-test")


def main():
    arguments = sys.argv[1:]
    if arguments == ["--self-test"]:
        return self_test()
    cache = None
    if len(arguments) == 4 and arguments[2] == "--cache":
        cache = Path(arguments[3])
    elif len(arguments) != 2:
        sys.exit(__doc__)
    if arguments[0] not in MODELS:
        sys.exit(__doc__)
    repository, revision, files = MODELS[arguments[0]]
    out = Path(arguments[1])
    if out.exists():
        fail(f"{out} exists already")
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent) as work:
        cache = cache or Path(work)
        cache.mkdir(parents=True, exist_ok=True)
        print(f"{repository}, revision {revision}")
        for name, (digest, size) in files.items():
            url = f"https://huggingface.co/{repository}/resolve/{revision}/{name}"
            fetch(url, cache / name, digest, size)
        # These models are under Apache-2.0, as is this repository.
        licence = Path(__file__).resolve().parent.parent / "LICENSE"
        # Under another name until it is complete.
        new = Path(work) / "model"
        build([cache / name for name in files], licence, new)
        os.rename(new, out)
    print(f"Ready: {out}")


if __name__ == "__main__":
    main()
