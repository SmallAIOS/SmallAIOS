# LLM operator contract

Version 1. The code is in `compute/src/contract.rs` (signatures),
`compute/src/backend.rs` (the back-end interface) and
`compute/src/cpu/scalar.rs` (the reference kernels).

The contract is the fixed list of numerical kernels one decoder step
needs. A CPU, GPU, add-in card or FPGA supports SmallAIOS language models
by implementing `ExecutionBackend` and running these kernels within the
stated tolerances. It is also the specification for hardware: an RTL
author needs this page, the conformance vectors and nothing else.

## Conventions

- Activations are `f32`, row-major, in host memory.
- Dimensions are at least 1.
- Arithmetic follows IEEE 754 through the formulas as written: NaN and
  infinity propagate, and are neither clamped nor skipped.
- A call that fails leaves its output and any cache unmodified.

## Kernels

| Kernel | Operands | Result | Parameters |
|---|---|---|---|
| `embed` | `tokens [n]`, `table [vocab, width]` | `Y[t] = scale · table[tokens[t]]`, `[n, width]` | `scale` |
| `linear` | `X [rows, in]`, `W [out, in]` | `Y = scale · X · Wᵀ`, `[rows, out]` | `scale` |
| `rms_norm` | `X [rows, width]`, `w [1, width]` | `Y[r,i] = X[r,i] · w[i] / sqrt(mean(X[r]²) + epsilon)` | `epsilon` |
| `rope` | `X [rows, heads, d]` | rotation below, same shape | `theta`, `position` |
| `attention` | `Q [rows, heads, d]`, `K`, `V [rows, kv_heads, d]`, cache | attention below, `[rows, heads, d]` | `scale`, `layer` |
| `gated_silu` | `gate [n]`, `up [n]` | `Y = gate / (1 + e^(−gate)) · up` | |
| `add_scaled` | `x [n]`, `y [n]` | `Y = x + alpha · y` | `alpha` |
| `select` | `logits [n]` | indices of the `k` largest values, largest first | `k` |

There is no bias in `linear`. The projection to logits is `linear` over
the last row with `scale = 1 / logits_scaling`.

**`rope`.** `d` is even. For each row `r` and `i` in `0 .. d/2`, with
`angle = (position + r) · theta^(−2i/d)`:

```
Y[i]       = X[i] · cos(angle) − X[i + d/2] · sin(angle)
Y[i + d/2] = X[i + d/2] · cos(angle) + X[i] · sin(angle)
```

This is the half-split layout. The angle needs more than `f32` precision:
at position 2²⁰ − 1, the highest allowed, an `f32` angle is off by up to
0.03 radian. The interleaved layout of other model
families would be a new contract version.

**`attention`.** `K` and `V` are appended to the layer's cache first. With
`P` positions cached before the call, query row `r` sees positions
`0 ..= P + r`. Query head `h` reads key/value head
`h / (heads / kv_heads)`.

```
score[t] = scale · Σ_i Q[r,h,i] · K[t,h',i]
Y[r,h]   = Σ_t softmax(score)[t] · V[t,h']
```

The softmax subtracts the largest score first. An infinite or NaN score
therefore makes that output row NaN. Rotation is not part of this
kernel; `Q` and `K` arrive already rotated.

**`select`.** Equal values are ordered by index, lowest first; `−0` equals
`0`; NaN ranks below every number. `k = 1` is arg-max.

## Attention cache

`create_cache` fixes the number of layers, the head shape and the
capacity in positions. A call that would pass the capacity fails and
leaves the cache unchanged. `truncate_cache(len)` forgets everything from
position `len` on in every layer: zero resets the cache, and a runtime
uses it to undo the layers a failed step had already extended.

## Weight encodings

| Encoding | Data | Scales | Status |
|---|---|---|---|
| `f32` | little-endian `f32` | none | in the reference |
| `bf16` | little-endian bfloat16 (top half of an `f32`) | none | in the reference |
| `q8` | signed 8-bit codes | one `f32` per row | defined, kernels to come |
| `q4` | signed 4-bit codes, two per byte | one `f16` per 32 columns | defined, kernels to come |

`embed`, `linear` and `rms_norm` read weights. A back end reports which
encodings it accepts for each. Weights are handed over once, with shared
ownership of the underlying mapping: a back end may read them in place or
copy them to its own memory.

## Tolerances

An element passes if `|got − expected| ≤ absolute + relative · |expected|`.
A result must also be finite exactly where the expected one is.

| Kernel | Absolute | Relative |
|---|---|---|
| `attention` | 2e-4 | 2e-4 |
| `select` | exact | exact |
| all others | 1e-4 | 1e-4 |

The scalar reference uses at most 1.6% of these on the version 1 vectors.

## Conformance

`compute/tests/vectors/v1/` holds the vectors: smallest shapes, widths
that are no multiple of a vector register, grouped-query ratios up to 4,
several steps of cache growth, both float encodings and non-finite input.
`tools/llm-fixtures/contract_vectors.py` computes them with NumPy in
double precision, independently of the Rust kernels, and documents the
file format.

```bash
just test-group compute-conformance                        # reference and harness
python3 tools/llm-fixtures/contract_vectors.py --check     # vectors reproduce bit for bit
```

A back end runs the same vectors by enabling the `conformance` feature of
`smallaios-compute` and calling `compute::conformance::run(&mut backend)`.
The report gives, for each kernel and encoding, a pass with the worst
deviation, a failure naming the vector and element, or `unsupported`. The
harness needs only `alloc`, so it can run in a bare-metal image.

## Changing the contract

A new kernel, encoding, signature or tolerance means a new
`CONTRACT_VERSION` and new vectors. A runtime refuses a back end that
implements a different version. Adding vectors for something version 1
already defines, such as `q8` and `q4`, does not change the version.
