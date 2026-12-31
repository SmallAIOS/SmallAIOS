#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Generate the conformance vectors of the LLM operator contract.

    python3 tools/llm-fixtures/contract_vectors.py           # write
    python3 tools/llm-fixtures/contract_vectors.py --check   # compare

Needs NumPy. Writes one file per kernel and a SHA-256 manifest to
compute/tests/vectors/v1/. The definitions here are written from
docs/llm-operator-contract.md, not from the Rust kernels: expected values
are computed in double precision and rounded once, so they check the Rust
reference as well as every other back end.

Reruns are bit-identical: inputs come from raw PCG64 output (which NumPy
keeps stable, unlike its distributions), sums are exactly rounded
(math.fsum), and no BLAS routine is involved.

File format, little-endian:

    file    = b"SLCV" version:u32 cases:u32 case*
    case    = name:str8 encoding:u8 params weight cache_capacity:u32
              steps:u32 step*
    str8    = length:u8 bytes
    params  = count:u8 f64*           (order: see PARAMS below)
    weight  = rows:u32 cols:u32 data:blob scales:blob   (0 x 0 for none)
    step    = operands:u8 operand* expected:operand
    operand = type:u8 blob            (0 = f32, 1 = u32)
    blob    = length:u32 bytes

Encoding is 0 none, 1 f32, 2 bf16, 3 q8, 4 q4.
"""

import argparse
import hashlib
import math
import pathlib
import struct
import sys

import numpy as np

VERSION = 1
SEED = 20261220
OUT = pathlib.Path(__file__).resolve().parents[2] / "compute/tests/vectors" / f"v{VERSION}"

NONE, F32, BF16 = 0, 1, 2
ENCODING_NAMES = {F32: "f32", BF16: "bf16"}

# Meaning of each kernel's parameters. Shapes that follow from operand
# lengths are still listed, so that a reader needs no inference.
PARAMS = {
    "embed": "tokens vocab width scale",
    "linear": "rows input output scale",
    "rms_norm": "rows width epsilon",
    "rope": "rows heads head_dim theta position",
    "attention": "heads kv_heads head_dim scale",
    "gated_silu": "len",
    "add_scaled": "len alpha",
    "select": "len k",
}


class Inputs:
    """Reproducible inputs, independent per kernel."""

    def __init__(self, kernel):
        stream = int.from_bytes(hashlib.sha256(kernel.encode()).digest()[:4], "little")
        self.bits = np.random.PCG64([SEED, stream])

    def uniform(self, shape, limit=1.0):
        """f32 values in [-limit, limit)."""
        raw = self.bits.random_raw(int(np.prod(shape))) >> np.uint64(11)
        unit = raw.astype(np.float64) * 2.0**-52 - 1.0
        return (unit * limit).astype(np.float32).reshape(shape)

    def integers(self, count, limit):
        return (self.bits.random_raw(count) % np.uint64(limit)).astype(np.uint32)


def encode(weight, encoding):
    """(stored bytes, the values they stand for)."""
    if encoding == F32:
        return weight.astype("<f4").tobytes(), weight
    codes = (weight.view(np.uint32) >> 16).astype("<u2")
    return codes.tobytes(), (codes.astype(np.uint32) << 16).view(np.float32)


def f64(x):
    return np.asarray(x, dtype=np.float64)


def elementwise(f, x):
    x = f64(x)
    return np.array([f(v) for v in x.ravel().tolist()], dtype=np.float64).reshape(x.shape)


def exact_sum(values):
    values = values.tolist()
    if all(math.isfinite(v) for v in values):
        return math.fsum(values)
    return sum(values)


def exp(v):
    if v > 700.0:
        return math.inf
    return math.exp(v)


# --- Kernel definitions -----------------------------------------------------


def embed(tokens, table, scale):
    return f64(table)[tokens.astype(np.int64)] * scale


def linear(x, w, scale):
    x, w = f64(x), f64(w)
    return np.array([[exact_sum(row * out) * scale for out in w] for row in x])


def rms_norm(x, w, epsilon):
    x = f64(x)
    mean = np.array([[exact_sum(row * row) / len(row)] for row in x])
    return x * f64(w) / np.sqrt(mean + epsilon)


def rope(x, theta, position):
    rows, _, dim = x.shape
    half = dim // 2
    angle = np.array(
        [[(position + r) * theta ** (-2.0 * i / dim) for i in range(half)] for r in range(rows)]
    )
    cos = elementwise(math.cos, angle)[:, None, :]
    sin = elementwise(math.sin, angle)[:, None, :]
    low, high = f64(x[..., :half]), f64(x[..., half:])
    return np.concatenate([low * cos - high * sin, low * sin + high * cos], axis=-1)


def attention(q, k, v, scale):
    """Uncached attention over every position, one output row per query."""
    rows, heads, dim = q.shape
    share = heads // k.shape[1]
    out = np.empty((rows, heads, dim))
    for h in range(heads):
        qh, kh, vh = f64(q[:, h]), f64(k[:, h // share]), f64(v[:, h // share])
        for r in range(rows):
            scores = np.array([exact_sum(qh[r] * kh[t]) * scale for t in range(r + 1)])
            weights = elementwise(exp, scores - np.max(scores))
            weights = weights / exact_sum(weights)
            for d in range(dim):
                out[r, h, d] = exact_sum(weights * vh[: r + 1, d])
    return out


def gated_silu(gate, up):
    return elementwise(lambda g: g / (1.0 + exp(-g)), gate) * f64(up)


def add_scaled(x, y, alpha):
    return f64(x) + alpha * f64(y)


def select(logits, k):
    order = sorted(
        range(len(logits)),
        key=lambda i: (math.isnan(logits[i]), 0.0 if math.isnan(logits[i]) else -logits[i], i),
    )
    return np.array(order[:k], dtype=np.uint32)


# --- Cases ------------------------------------------------------------------


def step(operands, expected):
    return operands, expected if expected.dtype == np.uint32 else expected.astype(np.float32)


def case(name, params, steps, encoding=NONE, weight=None, capacity=0):
    return dict(
        name=name, params=params, steps=steps, encoding=encoding, weight=weight, capacity=capacity
    )


def f32(v):
    """The double that equals `v` rounded to f32, as back ends receive it."""
    return float(np.float32(v))


def embed_cases(rng):
    for encoding in (F32, BF16):
        for tokens, vocab, width, scale in [(1, 1, 1, 1.0), (4, 9, 7, 12.0), (3, 5, 33, 0.3)]:
            table = rng.uniform((vocab, width))
            if width == 7:
                table[8, 3] = np.inf
            ids = rng.integers(tokens, vocab)
            ids[-1] = vocab - 1
            data, table = encode(table, encoding)
            scale = f32(scale)
            yield case(
                f"{tokens}x{vocab}x{width}-{ENCODING_NAMES[encoding]}",
                [tokens, vocab, width, scale],
                [step([ids], embed(ids, table, scale))],
                encoding,
                (vocab, width, data, b""),
            )


def linear_cases(rng):
    shapes = [
        (1, 1, 1, 1.0),
        (1, 7, 3, 1.0),
        (3, 17, 5, 0.25),
        (2, 33, 31, 1.0),
        (1, 64, 48, 0.1),
        (1, 131, 67, 1.0),
    ]
    for encoding in (F32, BF16):
        for special in (False, True):
            for rows, inputs, outputs, scale in shapes[2:4] if special else shapes:
                x = rng.uniform((rows, inputs), 4.0)
                if special:
                    x[0, inputs - 1] = np.nan
                    x[-1, 0] = np.inf
                data, w = encode(rng.uniform((outputs, inputs), 0.5), encoding)
                scale = f32(scale)
                yield case(
                    f"{rows}x{inputs}x{outputs}-{ENCODING_NAMES[encoding]}"
                    + ("-nonfinite" if special else ""),
                    [rows, inputs, outputs, scale],
                    [step([x], linear(x, w, scale))],
                    encoding,
                    (outputs, inputs, data, b""),
                )


def rms_norm_cases(rng):
    for encoding in (F32, BF16):
        for rows, width, epsilon, kind in [
            (1, 1, 1e-5, ""),
            (3, 7, 1e-6, ""),
            (2, 33, 1e-5, ""),
            (2, 9, 1e-5, "-zero"),
            (3, 9, 1e-5, "-nonfinite"),
        ]:
            x = rng.uniform((rows, width), 8.0)
            if kind == "-zero":
                x[0] = 0.0
            if kind == "-nonfinite":
                x[0, 4], x[1, 8] = np.nan, -np.inf
            data, w = encode(rng.uniform((1, width), 2.0), encoding)
            epsilon = f32(epsilon)
            yield case(
                f"{rows}x{width}-{ENCODING_NAMES[encoding]}{kind}",
                [rows, width, epsilon],
                [step([x], rms_norm(x, w, epsilon))],
                encoding,
                (1, width, data, b""),
            )


def rope_cases(rng):
    for rows, heads, dim, theta, position, special in [
        (1, 1, 2, 10000.0, 0, False),
        (1, 1, 2, 10000.0, 1, False),
        (5, 3, 6, 10000.0, 2, False),
        (2, 2, 34, 1e7, 4095, False),
        (2, 1, 64, 10000.0, (1 << 20) - 2, False),
        (2, 2, 6, 10000.0, 7, True),
    ]:
        x = rng.uniform((rows, heads, dim), 3.0)
        if special:
            x[0, 1, 2], x[1, 0, 5] = np.nan, np.inf
        yield case(
            f"{rows}x{heads}x{dim}-at-{position}" + ("-nonfinite" if special else ""),
            [rows, heads, dim, theta, position],
            [step([x], rope(x, theta, position))],
        )


def attention_cases(rng):
    for name, heads, kv_heads, dim, scale, lengths in [
        ("minimum", 1, 1, 1, 1.0, [1]),
        ("prefill", 3, 3, 5, 0.4, [6]),
        ("grouped-by-3", 6, 2, 7, 0.3, [4, 1, 1]),
        ("one-kv-head", 4, 1, 9, 0.2, [1, 1, 1, 1]),
        ("growth", 4, 2, 16, 0.25, [5, 1, 3, 1, 1, 7, 1]),
        ("sharp", 2, 1, 8, 30.0, [3, 2]),
        ("nonfinite", 2, 2, 5, 0.5, [2, 1]),
    ]:
        total = sum(lengths)
        q = rng.uniform((total, heads, dim), 2.0)
        k = rng.uniform((total, kv_heads, dim), 2.0)
        v = rng.uniform((total, kv_heads, dim), 2.0)
        if name == "nonfinite":
            q[0, 1, 2], v[1, 0, 3] = np.nan, np.inf
        scale = f32(scale)
        expected = attention(q, k, v, scale)
        ends = np.cumsum(lengths).tolist()
        steps = [
            step([q[a:b], k[a:b], v[a:b]], expected[a:b]) for a, b in zip([0] + ends, ends)
        ]
        yield case(name, [heads, kv_heads, dim, scale], steps, capacity=total)


def gated_silu_cases(rng):
    for n in (1, 7, 33, 100):
        gate, up = rng.uniform(n, 10.0), rng.uniform(n, 4.0)
        yield case(f"{n}", [n], [step([gate, up], gated_silu(gate, up))])
    gate = np.array([0, -0.0, 90, -90, 1000, -1000, 1e-20, -20, 20], dtype=np.float32)
    up = rng.uniform(len(gate), 4.0)
    yield case("extremes", [len(gate)], [step([gate, up], gated_silu(gate, up))])
    gate = np.array([np.nan, np.inf, -np.inf, 1, 1], dtype=np.float32)
    up = np.array([1, 1, 1, np.nan, 2], dtype=np.float32)
    yield case("nonfinite", [len(gate)], [step([gate, up], gated_silu(gate, up))])


def add_scaled_cases(rng):
    for n, alpha in [(1, 1.0), (7, 0.22), (33, -1.5), (100, 0.246)]:
        alpha = f32(alpha)
        x, y = rng.uniform(n, 10.0), rng.uniform(n, 10.0)
        yield case(f"{n}", [n, alpha], [step([x, y], add_scaled(x, y, alpha))])
    x = np.array([np.nan, np.inf, np.inf, 1, 1], dtype=np.float32)
    y = np.array([1, 1, -np.inf, np.nan, 1], dtype=np.float32)
    yield case("nonfinite", [len(x), 1.0], [step([x, y], add_scaled(x, y, 1.0))])


def select_cases(rng):
    def one(name, logits, k):
        logits = np.asarray(logits, dtype=np.float32)
        return case(name, [len(logits), k], [step([logits], select(logits.tolist(), k))])

    yield one("minimum", [3.0], 1)
    yield one("argmax", rng.uniform(1003, 20.0), 1)
    yield one("argmax-last", [1, 2, 3, 4, 5, 6, 7, 8, 9], 1)
    yield one("argmax-tie", [1, 5, 2, 5, 5], 1)
    yield one("top-50", rng.uniform(1003, 20.0), 50)
    yield one("top-ties", np.trunc(rng.uniform(301, 6.0)), 40)
    yield one("all", rng.uniform(19), 19)
    yield one("signed-zeros", [-0.0, 0.0, -0.0, 0.0], 4)
    yield one("nonfinite", [np.nan, -np.inf, 1, np.nan, np.inf, 0], 6)


# --- Writing ----------------------------------------------------------------


def blob(data):
    return struct.pack("<I", len(data)) + data


def operand(array):
    integer = array.dtype == np.uint32
    return bytes([integer]) + blob(array.astype("<u4" if integer else "<f4").tobytes())


def serialize(kernel, cases):
    out = [b"SLCV", struct.pack("<II", VERSION, len(cases))]
    for c in cases:
        assert len(c["params"]) == len(PARAMS[kernel].split()), kernel
        name = c["name"].encode()
        out += [bytes([len(name)]), name, bytes([c["encoding"], len(c["params"])])]
        out += [struct.pack("<d", p) for p in c["params"]]
        rows, cols, data, scales = c["weight"] or (0, 0, b"", b"")
        out += [struct.pack("<II", rows, cols), blob(data), blob(scales)]
        out.append(struct.pack("<II", c["capacity"], len(c["steps"])))
        for operands, expected in c["steps"]:
            out.append(bytes([len(operands)]))
            out += [operand(o) for o in operands]
            out.append(operand(expected))
    return b"".join(out)


def generate():
    # Overflow and invalid operations are part of the non-finite cases.
    np.seterr(all="ignore")
    files = {}
    for kernel in PARAMS:
        cases = list(globals()[f"{kernel}_cases"](Inputs(kernel)))
        files[f"{kernel}.bin"] = serialize(kernel, cases)
    manifest = "".join(
        f"{hashlib.sha256(data).hexdigest()}  {name}\n" for name, data in sorted(files.items())
    )
    files["SHA256SUMS"] = manifest.encode()
    return files


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="compare with the checked-in files")
    args = parser.parse_args()
    files = generate()
    total = sum(map(len, files.values()))
    if args.check:
        present = {p.name for p in OUT.iterdir()} if OUT.is_dir() else set()
        bad = sorted(
            name
            for name in present | set(files)
            if name not in present or files.get(name) != (OUT / name).read_bytes()
        )
        if bad:
            sys.exit(f"differ from a fresh run: {', '.join(bad)}")
        print(f"{len(files)} files reproduced bit for bit ({total} bytes)")
        return
    OUT.mkdir(parents=True, exist_ok=True)
    for name, data in files.items():
        (OUT / name).write_bytes(data)
    print(f"wrote {len(files)} files, {total} bytes, to {OUT}")


if __name__ == "__main__":
    main()
