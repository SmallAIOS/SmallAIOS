# Granite on the bare Orin, matrix products on the GPU

**OpenSpec change:** `orin-ga10b-compute-v1`, task 9.3 (step 10)
**Model:** `ibm-granite/granite-4.0-350m`, 704,786,224 bytes of BF16 weights, as in `granite-orin-bare-metal.md`
**Board:** Seeed reComputer J4012, Jetson Orin NX 16 GB, firmware 36.4.7, 19 V 2.34 A supply
**Software:** SmallAIOS at `c5e1849`, built with `just build-kernel-uefi-gpu-llm` (features `tegra234,boot-screen,orin-gpu,llm`), image SHA-256 `d59ffb8ffd136be23a168d106e7b935e70186e5e065299ccfaa556e24b8e063e` (the checksum of the built file, noted at the visit; the log does not carry it), started by UEFI from a USB stick. No Linux, no container, no CUDA runtime. NVIDIA's boot firmware and OP-TEE ran, as at every start of this board, and NVIDIA's signed GPU firmware (ACR, PMU, FECS, GPCCS), which the kernel loads from the stick. The six GPU kernels are our own.
**Date:** 2026-12-31, about 06:52 to 06:57 EST, one attended run from a cold start
**Serial log:** `2026-12-31-gpu-step10-run2.log`, not in the repository

The kernel asked "What is the capital of France?" (37 tokens with Granite's
chat format) three times in one boot, decoding greedily:

1. on the CPU alone, one core;
2. with every product of a weight matrix and a vector done by the GPU, timed;
3. the same once more, while the CPU compared every product.

Each time the answer was:

> The capital of France is Paris.

Its tokens, 791, 6864, 315, 9822, 374, 12366, 13 and then the end, equal the
recorded reference all three times.

**This is a hybrid.** The GPU did every product with a weight matrix: 169 for a
token whose logits are needed, 168 for each of the other 36 tokens of the
prompt, which need no head, 7,400 in all. Embedding, norms, rotary positions,
attention, activation, cache and the choice of each token ran on the CPU.

## Speed

| Measure | CPU alone | GPU for the matrix products |
|---|---|---|
| Prompt, 37 tokens | 2985 ms, 12.39 tokens/s | 3471 ms, 10.66 tokens/s |
| Answer, 7 steps | 1150 ms, 6.08 tokens/s | 824 ms, 8.49 tokens/s |

The answer is 1.40 times as fast with the GPU, and the prompt 0.86 times. A
likely reason, not measured apart: the CPU takes a piece of the prompt over the
weights once, and the GPU gets one vector for each launch.

| Measure of the timed answer | Value |
|---|---|
| Products, launches | 7,400 in 7,520 |
| Time in all | 4334 ms |
| Of it in launches | 1835 ms: 244 us each in the mean, 1597 us at most |
| The CPU's work beside each launch | 230 us |
| Weights read by the kernels | 12.86 GB/s |

The second pass, in which the CPU compares, took 17413 ms: 1818 ms in its
7,520 launches, 241 us each in the mean and 728 at most, 12.98 GB/s. The first
token alone, compared before the answer with the memory at 204 MHz: 184
launches of 450 us in the mean, 8.49 GB/s.

## Whether the numbers are right

| Check | Result |
|---|---|
| First token of the prompt, each product against the CPU's | 169 of 169 within the bound, 169 with the CPU's bits |
| Second pass, each product against the CPU's | 7,400 of 7,400 within the bound, 7,400 with the CPU's bits |
| Largest error | 0.0834 of the bound, in both |
| Logits of the timed answer against the second pass's | the same bits at all 8 positions |
| Logits of the timed answer against the CPU's | at most 0.000046, 0.000056, 0.000082, 0.000055, 0.000061, 0.000037, 0.000076, 0.000055 |
| Weights in the GPU's window after all passes | as written |
| Guard bands and the 4 MiB behind, in 120 s after the step | unchanged at 12 of 12 looks |
| Error words of the GPU | all read (`Error words not seen: 0`), and none with a new error bit: one would have ended the step |

## Rates, temperature, the rest

| Measure | Value |
|---|---|
| GPU clock (GPC 0) | 306 MHz of the 918 MHz it may have |
| GPUSYS clock | 918 MHz |
| Memory clock | 665.6 MHz after the answer and through the second pass; 204 MHz after the first token and in the watch. The power controller chose it |
| Chip temperature | 32.8 °C at most in the CPU's answer, 35.4 °C at most in the GPU step, 37.8 °C at most in the 279 s of the log |
| Fan | full speed, 6,184 rpm or more |
| Heartbeats | 279, none missing |
| Longest time without a look after the PMU | 23432 us, while the CPU worked for itself, in the answer |
| Longest time between two temperature checks, CPU's answer | 27 ms loading, 87 ms answering |
| Copy of the weights into the GPU's order | 704,643,072 bytes written and checked in 1967 ms |
| The channel's page | says it has read 108 entries of its ring |
| Most memory, CPU's answer | 67 MiB of heap, 11 KiB of stack; the model used 35 KiB of stack in the GPU step |

The speed stages that follow this run, and what each visit measured, are in
`granite-orin-speed.md`.

## What this run does not show

- **The whole model on the GPU.** Only the products with weight matrices ran there.
- **The products of the timed answer themselves.** Nobody compared them. Its logits have the bits of the compared pass's, which speaks against any fault that changes a logit. A very small fault can be rounded away before, and 171 products reach no logit.
- **Power.** It was not measured.
- **The GPU at its rate.** It ran at 306 MHz, a third of 918.
- **More than this.** One boot, one question, one model. Nothing about how good a 350M model's answers are.
- **The code as merged.** The board ran the image of `c5e1849`. A later merge changed how the kernel takes a pointer from UEFI when it opens a file, with the same results; that has run in QEMU only.

## A second boot, the same afternoon

2026-12-31, afternoon, attended, reported as the same image
(`d59ffb8f…e063e`; the log does not carry a checksum). Serial log:
`2026-12-31-gpu-step10-run3.log`, not in the repository. All ten GPU steps
passed again, and the CPU's answer and the GPU's answer are the same 7
tokens as in the run above.

| Measure | CPU alone | GPU for the matrix products |
|---|---|---|
| Prompt, 37 tokens | 2983 ms, 12.40 tokens/s | 3450 ms, 10.72 tokens/s |
| Answer, 7 steps | 1136 ms, 6.16 tokens/s | 833 ms, 8.40 tokens/s |

- Second pass: 7,400 of 7,400 products compared, all with the CPU's bits; of
  the token compared before, 169 of 169. `Error words not seen: 0`.
- The 120 s watch after the answer: FECS, GPCCS and the error word read the
  same at its end as at its start.
- The board was warm from the run before. Chip temperature: 48.0 °C at most,
  in the first seconds and in the CPU's answer; 45.2 °C at most in the GPU
  step; 40.7 °C at the end of the log. Fan at full speed, 6,195 rpm or more.
  362 heartbeats, none missing.

The two boots differ by about one percent in each rate. This is a second
boot of the same build, not a new measurement of anything else: what the
first run does not show, this one does not show either.

## The run before

On 2026-12-30, with `c9d775a`, the first token and the timed answer were right
(prompt 10.46 tokens/s, answer 8.22), and the second pass ended after 1,312 of
7,400 products, all with equal bits. The cause was ours: the CPU read a word in
four pieces while the GPU wrote it. See design decision 26 of the change.
