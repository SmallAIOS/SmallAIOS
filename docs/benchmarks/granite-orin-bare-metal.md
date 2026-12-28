# Granite on the bare Orin: first answer

**OpenSpec change:** `orin-baremetal-llm-cpu-v1`, task 4.3
**Model:** `ibm-granite/granite-4.0-350m`, revision `bd8a1497065c0d6ba1ef19af6b0d2b14bacf71c2` (Apache-2.0), 704,786,224 bytes of BF16 weights
**Board:** Seeed reComputer J4012, Jetson Orin NX 16 GB, firmware 36.4.7, 19 V 2.34 A supply
**Software:** SmallAIOS at `332227e`, features `tegra234,boot-screen,llm`, started by UEFI from a USB stick. No Linux, container or NVIDIA runtime was running. NVIDIA's boot firmware and OP-TEE were, as at every start of this board.
**Build profile:** release, `opt-level = "z"`, LTO; plain Rust kernels, one core
**Date:** 2026-12-28, one attended run

The kernel asked "What is the capital of France?" (37 tokens with Granite's
chat format) and decoded greedily. It answered:

> The capital of France is Paris.

Prompt and answer token ids equal the recorded reference.

| Measure | Value |
|---|---|
| Read model from USB, check SHA-256 | 3.6 s + 4.4 s |
| Read tokenizer, build model | 0.82 s + 0.14 s |
| Prompt, 37 tokens | 15.4 s (2.40 tokens/s) |
| Answer, 7 steps | 4.1 s (1.69 tokens/s) |
| Longest time between two checks | 35 ms loading, 162 ms answering (limit 2 s) |
| Most heap used, weights not included | 63 MiB |
| Most stack used | 10 KiB of 1 MiB |
| Chip temperature | 34.4 °C before, 35.8 °C at the most during the answer |
| Fan | full speed, 6,205 rpm or more |
| Heartbeats | none missing |

This is the baseline for group 5 of the change: building for speed, NEON,
more cores. It is one run with one prompt and says nothing about how good a
350M model's answers are.
