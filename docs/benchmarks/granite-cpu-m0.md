# Granite on CPU: M0 demonstration

**OpenSpec change:** `granite-cpu-inference-v1` — tasks 6.2 and 6.3
**Model:** `ibm-granite/granite-4.0-350m`, revision `bd8a1497065c0d6ba1ef19af6b0d2b14bacf71c2` (Apache-2.0) — 352,379,904 parameters, 704,786,224 bytes of BF16 weights
**Host:** x86-64 cloud VM, Intel Xeon @ 2.10 GHz, 4 virtual cores, 15 GiB RAM (shared host; timings vary between runs)
**Build profile:** `cargo test --release --features safetensors` (the workspace release profile: `opt-level = "z"`, LTO)
**Date:** 2026-12-20

## What was run

`onnx-rt/tests/granite_checkpoint.rs`, test `greedy_decode_matches_the_reference`:
`CpuDecoderSession` opens the checkpoint directory, the prompt is the
Granite chat template applied to one user message ("What is the capital
of France?", 37 tokens with the default system message), and the
generation loop decodes greedily.

```bash
SMALLAIOS_GRANITE_DIR=/path/to/granite-4.0-350m \
  cargo test --release -p smallaios-onnx-rt --features safetensors \
  --test granite_checkpoint -- --ignored --nocapture
```

Expected values come from the reference implementation (transformers
5.27.1, torch 2.16.0, `float32` activations), recorded by
`tools/llm-fixtures/granite_reference.py` into
`onnx-rt/tests/fixtures/granite-4.0-350m/`.

## Correctness

| Check | Result |
|-------|--------|
| Answer | "The capital of France is Paris." — the 7 generated tokens and the end-of-sequence stop equal the reference |
| Next-token logits after the prompt (8 strongest) | largest difference 0.0003 (tolerance 0.05) |
| Tokenizer, 38 strings (ASCII, eight scripts, emoji, code, whitespace, special tokens) | token ids identical; decode identical |
| Chat prompts (system + user, user only, multi-turn) | rendered text and token ids identical |

The same checkpoint served by the container
(`smallaios-container --features safetensors`) returned the same answer
from `POST /v1/chat/completions`, and streamed "Red, blue, yellow." from
`POST /v1/messages` with `"stream": true`.

## Speed and memory

Three runs on the host above.

| Measure | Run 1 | Run 2 | Run 3 |
|---------|-------|-------|-------|
| Load (memory-map weights, build graph) | 0.04 s | 0.05 s | 0.06 s |
| Prefill, 37 tokens | 6.5 s (5.7 tokens/s) | 8.6 s (4.3 tokens/s) | 9.2 s (4.0 tokens/s) |
| Decode, 7 tokens | 1.6 s (4.4 tokens/s) | 2.8 s (2.5 tokens/s) | 2.7 s (2.6 tokens/s) |
| Peak resident memory | 864 MiB | 864 MiB | 864 MiB |
| Weights held outside the mapping | 8.2 MiB | | |

Decode time is the generation call minus a separately timed prefill, so
it is approximate.

## Reading the numbers

- These are the baseline for `llm-operator-contract-v1` (M1), not a
  target. The kernels are scalar Rust, built for size, and convert BF16
  weights to `f32` as they go; the only parallelism is splitting large
  projections across cores.
- A decode step is about 250 million multiply-adds for the 28 layers
  plus 103 million for the output projection over the 100,352-token
  vocabulary (tied to the embedding matrix), so the output projection
  alone is roughly 30% of a step.
- Peak memory is the 672 MiB weight mapping (page cache, shared and
  reclaimable) plus the rotary tables, activations and cache.

## Update 2026-12-24

After the review fixes on the same branch, prefill computes the output
projection for the last position only. One run on the same 4-vCPU
machine class, same build profile and prompt: prefill 37 tokens in
4.08 s (9.1 tokens/s), decode 7 tokens in about 2.34 s (3.0 tokens/s),
peak resident memory 722 MiB, worst logit delta 0.0003, same answer.
The table above is the original M0 measurement and was not re-run in
full.
