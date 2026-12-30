#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Run SmallAIOS's GPU kernels on this PC's GPU and compare with the CPU
(OpenSpec orin-ga10b-compute-v1, design decision 13).

Usage: run_gpu_kernels.py [--ptxas FILE] [--driver LIBCUDA]

Needs an NVIDIA GPU of generation sm_86, its driver, ptxas and NumPy. Builds the
kernels for sm_86 and compares every result bit by bit. That tests the source
and the arithmetic. It tests neither the machine code for the Orin nor our own
way to launch it.

The endless kernel runs only with a limit. Without one it could hang the display.
"""

import argparse
import ctypes as C
import math
import random
import re
import sys
import tempfile
import time
from pathlib import Path

import numpy as np

import build_gpu_kernels as builder

BLOCKS = (1, 7, 32, 33, 64, 256, 1024)
# Bytes around each buffer that no kernel may change.
GUARD = 1024
OLD = 0xA5
MULTIPLIER = 0x9E3779B1
# Rows and columns of the matrices on the board (design decision 24), and one
# whose last block is only partly used.
SHAPES = ((256, 1024), (1024, 1024), (4096, 1024), (1024, 2048), (6272, 1024), (7680, 1024),
          (224, 64))
# Some milliseconds.
MOST_ROUNDS = 100_000

fmaf = C.CDLL("libm.so.6").fmaf
fmaf.restype, fmaf.argtypes = C.c_float, (C.c_float,) * 3


class Gpu:
    def __init__(self, library):
        self.library = C.CDLL(library)
        device = C.c_int()
        self.context = C.c_void_p()
        self.call("cuInit", 0)
        self.call("cuDeviceGet", C.byref(device), 0)
        major, minor = C.c_int(), C.c_int()
        self.call("cuDeviceComputeCapability", C.byref(major), C.byref(minor), device)
        if (major.value, minor.value) != (8, 6):
            sys.exit(f"ERROR: this GPU is sm_{major.value}{minor.value}, need sm_86")
        self.call("cuCtxCreate_v2", C.byref(self.context), 0, device)

    def call(self, name, *arguments):
        if error := getattr(self.library, name)(*arguments):
            sys.exit(f"ERROR: {name} gives error {error}")

    def load(self, image):
        with tempfile.NamedTemporaryFile(suffix=".cubin") as file:
            file.write(image)
            file.flush()
            module = C.c_void_p()
            self.call("cuModuleLoad", C.byref(module), file.name.encode())
        return module

    def launch(self, module, name, blocks, threads, *arguments):
        """Arguments: ctypes arrays, which become buffers and get the result
        back, and numbers. Returns the seconds it took."""
        if name == "endless" and not 0 < arguments[-1] <= MOST_ROUNDS:
            sys.exit("ERROR: the endless kernel needs a limit on this PC")
        function = C.c_void_p()
        self.call("cuModuleGetFunction", C.byref(function), module, name.encode())
        values, buffers = [], []
        for argument in arguments:
            if isinstance(argument, int):
                values.append(C.c_uint32(argument))
                continue
            address, size = C.c_uint64(), C.sizeof(argument)
            self.call("cuMemAlloc_v2", C.byref(address), C.c_size_t(size + 2 * GUARD))
            content = bytes([OLD]) * GUARD + bytes(argument) + bytes([OLD]) * GUARD
            self.call("cuMemcpyHtoD_v2", address, content, C.c_size_t(len(content)))
            buffers.append((address, argument))
            values.append(C.c_uint64(address.value + GUARD))
        pointers = (C.c_void_p * len(values))(*[C.addressof(value) for value in values])
        begin = time.monotonic()
        self.call("cuLaunchKernel", function, blocks, 1, 1, threads, 1, 1, 0, None, pointers, None)
        self.call("cuCtxSynchronize")
        took = time.monotonic() - begin
        for address, argument in buffers:
            size = C.sizeof(argument)
            content = C.create_string_buffer(size + 2 * GUARD)
            self.call("cuMemcpyDtoH_v2", content, address, C.c_size_t(len(content)))
            self.call("cuMemFree_v2", address)
            if {*content.raw[:GUARD], *content.raw[GUARD + size :]} != {OLD}:
                sys.exit(f"FAIL {name}: wrote outside its buffer")
            C.memmove(argument, content.raw[GUARD : GUARD + size], size)
        return took


def bits(values):
    """Exact, but one NaN is as good as another."""
    return [None if math.isnan(v) else bytes(C.c_float(v)) for v in values]


def floats(values):
    return (C.c_float * len(values))(*values)


def any_float():
    return C.c_float.from_buffer(C.c_uint32(random.getrandbits(32))).value


def vector_add(gpu, module, threads):
    special = [0.0, -0.0, 1e-45, -1e-45, 1.1754942e-38, 3.4028235e38, -3.4028235e38,
               math.inf, -math.inf, math.nan, 1.0, 5.9604645e-08]
    pairs = [(x, y) for x in special for y in special]
    pairs += [(any_float(), any_float()) for _ in range(5000 + threads // 2)]
    a, b = floats([x for x, _ in pairs]), floats([y for _, y in pairs])
    before = [any_float() for _ in range(3)]
    # The last block is only partly used, and three elements behind `n` stay.
    c = floats([0.0] * len(pairs) + before)
    gpu.launch(module, "vector_add", -(-len(c) // threads), threads, a, b, c, len(pairs))
    return bits(c) == bits([C.c_float(x + y).value for x, y in zip(a, b)] + before)


def block_dot(gpu, module, threads):
    """The CPU adds in the GPU's order, so the results are equal, not near."""
    blocks, each = 40, 1500
    a = floats([random.uniform(-1, 1) for _ in range(blocks * each)])
    b = floats([random.uniform(-1, 1) for _ in range(blocks * each)])
    out, want = floats([math.nan] * blocks), []
    for first in range(0, blocks * each, each):
        total = C.c_float(0)
        for thread in range(threads):
            part = 0.0
            for i in range(first + thread, first + each, threads):
                part = fmaf(a[i], b[i], part)
            total.value += part
        want.append(total.value)
    gpu.launch(module, "block_dot", blocks, threads, a, b, out, each)
    return bits(out) == bits(want)


def after(rounds, x):
    """What `rounds` steps make of x, without a loop over them."""
    power = pow(MULTIPLIER, rounds, (MULTIPLIER - 1) << 32)
    return (x * power + (power - 1) // (MULTIPLIER - 1)) % 2**32


def steps(gpu, module, name, blocks, threads, rounds):
    out = (C.c_uint32 * (blocks * threads))(*[OLD] * (blocks * threads))
    took = gpu.launch(module, name, blocks, threads, out, rounds)
    return list(out) == [after(rounds, i) for i in range(len(out))], took


def pass_on(gpu, module, threads, rounds):
    blocks = 3
    out = (C.c_uint32 * (blocks * threads))()
    gpu.launch(module, "pass_on", blocks, threads, out, rounds)
    want = [after(t * rounds, block * threads + t) for block in range(blocks) for t in range(threads)]
    # Thread t shows the value of the next one, the last thread that of the first.
    return list(out) == [want[i // threads * threads + (i + 1) % threads] for i in range(len(want))]


def mix(values):
    """As in arch/nvidia/src/tegra234/channel.rs."""
    values = values * np.uint64(11400714819323198485)
    values = (values ^ values >> np.uint64(32)) * np.uint64(13787848793156543929)
    return values ^ values >> np.uint64(29)


def board_numbers(seed, rows, cols):
    """The numbers of arch/nvidia/src/tegra234/matrix.rs: words of four BF16 by
    their place in memory, and one vector."""
    at = np.arange(rows * cols // 4, dtype=np.uint64) + np.uint64(seed)
    words = (mix(at) & np.uint64(0x83FF83FF83FF83FF)) + np.uint64(0x3B003B003B003B00)
    at = np.arange(cols, dtype=np.uint64) + np.uint64(seed + (1 << 40))
    vector = (mix(at) & np.uint64(0x80FFFFFF)).astype(np.uint32) + np.uint32(0x3F000000)
    return words, vector.view(np.float32)


def by_rows(words, rows, cols):
    """The matrix that `words` hold in panels of 32 rows."""
    panels = words.view(np.uint16).reshape(rows // 32, cols // 4, 32, 4)
    pieces = panels.transpose(0, 2, 1, 3).reshape(rows, cols).astype(np.uint32) << 16
    return pieces.view(np.float32)


def mv_panel(gpu, module, threads, words, vector, rows, cols):
    """What the GPU makes of it, and nothing behind the last row."""
    behind = 5
    y = (C.c_float * (rows + behind))(*[math.nan] * rows, *range(behind))
    w = (C.c_uint64 * len(words)).from_buffer_copy(words)
    x = (C.c_float * cols).from_buffer_copy(vector)
    gpu.launch(module, "mv_panel", -(-(rows + behind) // threads), threads, w, x, y, rows, cols)
    return np.array(y[:rows], np.float32), y[rows:] == [*range(behind)]


def product(matrix, vector):
    """In the kernel's order. Only for the board's numbers: with them the sum in
    f64 is exact, so rounding it to f32 is the fused operation."""
    wide = matrix.astype(np.float64) * vector.astype(np.float64)
    parts = np.zeros((4, len(matrix)), np.float32)
    for column in range(matrix.shape[1]):
        part = column % 4
        parts[part] = (wide[:, column] + parts[part].astype(np.float64)).astype(np.float32)
    result = (parts[0] + parts[1]) + (parts[2] + parts[3])
    return result, wide.sum(axis=1), np.abs(wide).sum(axis=1)


def board_matrix(gpu, module, rows, cols):
    """The bits, and the limit that decides on the board, for all block sizes."""
    words, vector = board_numbers(random.getrandbits(48), rows, cols)
    want, exact, size = product(by_rows(words, rows, cols), vector)
    steps = (cols // 4 + 2) * 2.0**-24
    limit = steps / (1 - steps)
    for threads in (1, 7, 32, 64, 128, 256):
        got, kept = mv_panel(gpu, module, threads, words, vector, rows, cols)
        ok = kept and got.tobytes() == want.tobytes()
        error = (np.abs(got.astype(np.float64) - exact) / size).max()
        yield ok and error <= limit, (f"mv_panel, {rows}x{cols}, blocks of {threads}: "
                                      f"error {error:.1e}, limit {limit:.1e}")


def any_matrix(gpu, module, rows, cols, usual):
    """Any BF16, or usual ones, against the C library's fused operation."""
    if usual:
        pieces = np.random.normal(0, 0.05, rows * cols).astype(np.float32).view(np.uint32) >> 16
        vector = np.random.normal(0, 1, cols).astype(np.float32)
    else:
        pieces = np.random.randint(0, 2**16, rows * cols)
        vector = np.random.randint(0, 2**32, cols, np.uint32).view(np.float32)
    words = pieces.astype(np.uint16).view(np.uint64)
    want = []
    for row in by_rows(words, rows, cols):
        parts = [0.0] * 4
        for column, (weight, x) in enumerate(zip(row.tolist(), vector.tolist())):
            parts[column % 4] = fmaf(weight, x, parts[column % 4])
        half = [C.c_float(parts[i] + parts[i + 1]).value for i in (0, 2)]
        want.append(C.c_float(sum(half)).value)
    got, kept = mv_panel(gpu, module, 128, words, vector, rows, cols)
    return kept and bits(got.tolist()) == bits(want)


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--ptxas", type=Path, default=Path("/usr/local/cuda-12.6/bin/ptxas"))
    parser.add_argument("--driver", default="libcuda.so.1")
    options = parser.parse_args()
    # The CPU side has to be right first.
    x = 5
    for rounds in range(50):
        assert after(rounds, 5) == x
        x = (x * MULTIPLIER + 1) % 2**32

    seed = random.randrange(2**32)
    random.seed(seed)
    np.random.seed(seed)
    print(f"seed {seed}")
    failed = False

    def result(ok, what):
        nonlocal failed
        failed |= not ok
        print(f"{'PASS' if ok else 'FAIL'} {what}", flush=True)

    try:
        _, ptx, image, _ = builder.build("sm_86", ptxas=options.ptxas)
        # The same kernels without barriers: does pass_on notice?
        broken, removed = re.subn(r"\n\s*bar\.sync\s+0;", "", ptx)
        assert removed == 2
        with tempfile.TemporaryDirectory() as work:
            broken = builder.assemble(broken, "sm_86", options.ptxas, Path(work))
    except builder.Refused as why:
        sys.exit(f"ERROR: {why}")

    gpu = Gpu(options.driver)
    module = gpu.load(image)
    for threads in BLOCKS:
        result(vector_add(gpu, module, threads), f"vector_add, blocks of {threads}")
        result(block_dot(gpu, module, threads), f"block_dot, blocks of {threads}")
        rounds = random.randrange(1000, 2000)
        result(pass_on(gpu, module, threads, rounds), f"pass_on, blocks of {threads}, {rounds} rounds")
        for name, rounds in (("write_last", 0), ("write_last", 1), ("write_last", 99_999),
                             ("endless", 1), ("endless", 99_999)):
            ok, _ = steps(gpu, module, name, 3, threads, rounds)
            result(ok, f"{name}, blocks of {threads}, {rounds} rounds")
    for rows, cols in SHAPES:
        for ok, what in board_matrix(gpu, module, rows, cols):
            result(ok, what)
    result(any_matrix(gpu, module, 256, 1024, True), "mv_panel, usual BF16")
    result(any_matrix(gpu, module, 256, 64, False), "mv_panel, any BF16")
    for rounds in (10_000_000, 100_000_000):
        ok, took = steps(gpu, module, "write_last", 1, 256, rounds)
        result(ok, f"write_last, {rounds} rounds in {took * 1000:.0f} ms")
    broken = gpu.load(broken)
    for threads in (64, 256, 1024):
        # New rounds each time: shared memory may still hold the last answer.
        noticed = sum(not pass_on(gpu, broken, threads, random.randrange(1000, 2000)) for _ in range(20))
        result(noticed == 20, f"pass_on without its barrier, blocks of {threads}: wrong in {noticed} of 20")
    gpu.call("cuCtxDestroy_v2", gpu.context)
    sys.exit(failed)


if __name__ == "__main__":
    main()
