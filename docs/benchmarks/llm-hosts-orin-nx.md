# SmallAIOS beside other LLM hosts on the Orin NX: method and expectations

**OpenSpec change:** `llm-host-comparison-v1`, tasks 2.1 to 2.7
**Board:** Seeed reComputer J4012, Jetson Orin NX 16 GB on a J401 carrier, L4T 36.4.7
**Model:** `ibm-granite/granite-4.0-350m`, revision `bd8a1497065c0d6ba1ef19af6b0d2b14bacf71c2` (Apache-2.0), BF16 weights
**Written:** 2026-12-31, before the first counted run
**Results added:** 2026-12-31, after method, margin and expectations were committed and pushed (`ad12081`)

This page fixes how the comparison is made, what makes a run count, and what
we expect, so that none of it can be bent to fit a result later. All of that
was written and committed before the first counted run. The sections "The
visit of 2026-12-31", "First counted run" and "First table" were added after
it. Changed
elsewhere for it: this paragraph, the page's head, one sentence of the trial's
section, and the list of changes to the board with the state below it.

**One sentence of the method was changed after the counted run**, in the
section "What a speed is": for SmallAIOS the table now shows the rate that its
kernel printed, after a check against the kernel's counts and times, and not a
rate made from the whole milliseconds that the kernel prints. The reason is
below that sentence. It lowers three figures of SmallAIOS by 0.01 tokens/s and
changes no figure of llama.cpp and no factor.

**The first result: llama.cpp on the GPU is faster than SmallAIOS.** With
Linux as found, its answer rate is about 2.1 times that of SmallAIOS with the
GPU (17.77 against 8.49 tokens/s), and its prompt rate about 67 times (710
against 10.66 tokens/s). **Not at equal clocks, and provisional.** Linux ran the GPU at 612
MHz with 2 of its 4 units and the memory at 2133 MHz; SmallAIOS ran the GPU at
306 MHz with 4 units, and its memory was at 204 and 665.6 MHz. The answer has
7 steps, and SmallAIOS's figures are from a single boot. Both gave the
reference answer. The table is in the section "First table".

One thing must be said at once. **A trial of llama.cpp ran on the board before
this page was written.** It does not count, and its figures are in a section
of their own below. In it llama.cpp on the GPU was faster than SmallAIOS: about
twice as fast with the answer and about 66 times with the prompt. That is not
at equal clocks, and it is provisional: it rests on 7 answer steps. Nobody
should read the expectations below as written in ignorance of that.

## What is compared

SmallAIOS runs on the bare board: no Linux, no container, no CUDA runtime. The
other hosts run on the board's own Linux (L4T), each in a pinned container:

| Host | Version | Image |
|---|---|---|
| llama.cpp | b8708, CUDA 12.6, L4T r36.4 | `ghcr.io/nvidia-ai-iot/llama_cpp@sha256:8fa5df9a76d3ddce89ade0ae67822afdfac27a5fe3a9e5eff7b6dfd72cd34f6b` |
| vLLM, second | 0.19.0, CUDA 12.6, L4T r36.4 | `ghcr.io/nvidia-ai-iot/vllm@sha256:817f0f940d2d9c9067d861d2118d7bf58c40873598f0c35e19c8516269ebc4bd` |

All get the same board, the same weights, the same prompt as token ids (not
text for the host's own chat format), greedy choice, one request at a time, and
no reuse of an earlier prompt. Pins, options and setups are in
`bench/configs/llm-hosts.json`. The script `bench/scripts/llm_hosts.py` checks
the board, starts one host, measures and stops it; its help describes the
result file.

## The weights are the same

SmallAIOS and vLLM read IBM's safetensors file. llama.cpp needs a GGUF file.
IBM publishes one, `granite-4.0-350m-bf16.gguf` (708,439,456 bytes, SHA-256
`431e956cac90a7e4d36a9b37bb086c413491c598bb51f90ada8e0c75d0219645`), and its
page does not say which revision it was made from. So we made our own from the
pinned revision and compared (task 2.1, on the PC, 2026-12-31):

| Check | Result |
|---|---|
| Our conversion with `convert_hf_to_gguf.py` of llama.cpp b8708, `--outtype bf16`, model card in the directory | **the same file as IBM's, byte for byte**: same size, same SHA-256 |
| The same without the model card | 6 descriptive header keys are missing (licence, tags, base model); all tensors equal |
| Tensors compared by name, data type, shape and SHA-256 of the bytes | 254 of 254 equal; none differs; none without a partner on either side |
| Tensors of the GGUF file traced to the safetensors file by their bytes, without a table of names | 254 of 254, and they use all 226 safetensors tensors |
| The trace checked against itself: same layer number on both sides, and the same pairing of names in all 28 layers | no exception |

The GGUF file has 28 tensors more than the safetensors file because the
converter cuts one matrix of each of the 28 layers in two. In detail, the 254
tensors are: 85 with the bytes of a safetensors tensor as they are; 56 halves
of the 28 cut matrices; 57 vectors stored as 32-bit floats whose values are
the bfloat16 values unchanged; and 56 query and key matrices whose rows the
converter puts in another order, in blocks of 64 rows, because llama.cpp pairs
neighbouring rows for the rotary position code. 64 rows are one attention head
(1024 rows, 16 heads). The check accepts that one kind of order and no other;
it finds the block size itself and reports it.

The names pair like this in every layer (N is the layer number):

| GGUF tensor | Safetensors tensor | Form | Count |
|---|---|---|---|
| `blk.N.attn_q.weight` | `model.layers.N.self_attn.q_proj.weight` | rows in blocks of 64 | 28 |
| `blk.N.attn_k.weight` | `model.layers.N.self_attn.k_proj.weight` | rows in blocks of 64 | 28 |
| `blk.N.attn_v.weight` | `model.layers.N.self_attn.v_proj.weight` | as it is | 28 |
| `blk.N.attn_output.weight` | `model.layers.N.self_attn.o_proj.weight` | as it is | 28 |
| `blk.N.attn_norm.weight` | `model.layers.N.input_layernorm.weight` | as 32-bit floats | 28 |
| `blk.N.ffn_gate.weight` | `model.layers.N.shared_mlp.input_linear.weight` | first half | 28 |
| `blk.N.ffn_up.weight` | `model.layers.N.shared_mlp.input_linear.weight` | second half | 28 |
| `blk.N.ffn_down.weight` | `model.layers.N.shared_mlp.output_linear.weight` | as it is | 28 |
| `blk.N.ffn_norm.weight` | `model.layers.N.post_attention_layernorm.weight` | as 32-bit floats | 28 |
| `output_norm.weight` | `model.norm.weight` | as 32-bit floats | 1 |
| `token_embd.weight` | `model.embed_tokens.weight` | as it is | 1 |

**What these checks show, and what they do not.** The comparison by name shows
that IBM's file and our conversion hold the same tensors. The trace shows that
no weight of the pinned revision was changed, left out or made up. Bytes alone
cannot show that every weight stands under the right name and in the right
form; the check of the trace against itself catches a fault in one layer, but
a fault made alike in all 28 layers of both files would pass. That the names
and forms as a whole are what llama.cpp expects rests on the converter, which
is llama.cpp's own at the pinned version, and on the table above, which a
reader can check. A review made the conversion a second time on the same day
and got the same file; it also changed copies of the file on purpose (one bit
in a tensor, two rows exchanged, a matrix left in its original row order, two
layers' matrices under each other's name, a data type, a shape, a name), and
the script ended with an error each time.

**So IBM's file is used**, and our own conversion is not needed. Had one tensor
differed, our own file would have been used instead; `gguf_compare.py` ends
with an error in that case.

The comparison is `bench/scripts/gguf_compare.py`, its result
`docs/benchmarks/data/llm-hosts-orin-nx/weights/gguf-compare.json`. The
converter ran with the versions its requirements file names (torch 2.6.0,
numpy 1.26.4, transformers 4.57.6) and with the `gguf` module of the same
source tree. To repeat it, put the files of the pinned revision in a directory
`granite-4.0-350m`, the model card `README.md` among them, and run:

```bash
python3 convert_hf_to_gguf.py granite-4.0-350m --outtype bf16 --outfile own.gguf
python3 bench/scripts/gguf_compare.py own.gguf granite-4.0-350m-bf16.gguf \
    --safetensors granite-4.0-350m/model.safetensors
```

## Questions, and when an answer counts

| Question | Prompt | Answer | For |
|---|---|---|---|
| Recorded: "What is the capital of France?" | 37 tokens | 8 tokens, 7 steps | is it right; every engine; first milestone |
| Longer, not recorded yet (task 3.1) | 300 to 512 tokens | cut at 128 tokens | steady rates |

The reference answer is made on a PC with the model's reference implementation
and float32 activations (`tools/llm-fixtures/granite_reference.py`,
`onnx-rt/tests/fixtures/granite-4.0-350m/reference.json`). For the recorded
question it is the tokens 791, 6864, 315, 9822, 374, 12366, 13 and the end
token 100257: "The capital of France is Paris."

**A speed is reported only for a setup that gives these 8 tokens.** A run with
another answer is kept as failed and is in no speed table. For the longer
question the position of the first token that differs is reported beside the
speed.

### The margin for "differs by rounding"

Hosts calculate with 16-bit numbers in places, so an answer can leave the
reference through rounding alone. One exception keeps that from removing a
host: if the first other token is the reference's second choice at that place,
and the two logits are closer than a margin, the setup is marked "differs by
rounding" and keeps its speed.

The margin is fixed here, before the runs (task 2.2):

| Figure | Value |
|---|---|
| **Margin** | **2.155** |
| How it is made | twice the largest change of a logit when the reference runs with bfloat16 instead of float32 activations, over all 100,352 logits at each of the 8 answer tokens, with the reference answer fed in |
| Largest change of a logit | 1.077 |
| The same, if only the two strongest logits at each token are counted | 0.219, which would give a margin of 0.438 |
| Closest second choice in the recorded answer | 6.977 behind the first, at the first token |
| Answer with bfloat16 activations | the same 8 tokens |

The gaps between first and second choice at the 8 tokens are 6.98, 12.82, 9.44,
17.76, 10.54, 8.63, 7.56 and 7.20. All are far above the margin in either
reading. **So for the recorded question nothing can differ by rounding: any
other token fails the run.** The margin will matter for the longer question,
which gets figures of its own.

The design's sentence allows both readings of "a logit". The wider one was
taken, as the sentence stands. It is the more lenient one for a host. The owner
may prefer the narrower one; it has to be settled before the longer question
is run.

## What a speed is

- **Prompt rate:** prompt tokens divided by the time until the first answer
  token is known.
- **Answer rate:** the answer tokens after the first, the end token included,
  divided by the time between the first and the last. For the recorded question
  that is 7 steps.

Every rate of a host is calculated by the script from counts and
milliseconds. A rate that a host prints is not used: llama.cpp divides 8
tokens by the time of 7 steps, which is 14 % too much for this answer.

**Changed on 2026-12-31, after the counted run.** Until then this paragraph
said the same of every engine, SmallAIOS included. SmallAIOS's kernel counts
as this page does, 7 steps for 8 tokens. It prints its times in whole
milliseconds, cut off, and its rates rounded from a finer counter
(`onnx-rt/src/llm/report.rs`). A rate made again from the cut-off
milliseconds can only come out the same or higher: for the run below it gave
12.40, 6.09 and 8.50 tokens/s where the kernel printed 12.39, 6.08 and 8.49.
The table had those higher figures for a few hours, in commits that were not
pushed. Now `serial` checks that each rate the kernel printed fits its count
and its time, to the millisecond, and the table shows the kernel's rate. A log
where they do not fit gives no speed. The check is also there because a serial
line can lose a character: "824 ms" read as "24 ms" would have given 292
tokens/s.

Times taken inside an engine and times taken by a client over HTTP stay in
separate columns:

| System | Engine times | Client times |
|---|---|---|
| SmallAIOS, bare board | its report on serial | none: no network driver |
| llama.cpp | `timings` of `/completion` | the script, same request, on 127.0.0.1 |
| vLLM | `/metrics`, difference before and after the request | the script, `/v1/completions` |

Each setup under Linux runs once without counting and then 5 times. A setup on
the bare board runs in at least 3 boots. Median, lowest and highest are
reported with the number of runs, and a figure from one run is marked as such.

## Power settings and limits

SmallAIOS takes the clock rates it finds after the boot firmware. Linux chooses
its own through a power mode. This board's Linux offers MAXN, 10W, 15W (its
default, and the mode it was found in) and 25W.

| Setting | Linux side | Answers |
|---|---|---|
| 0, as found | nothing changed; on 2026-12-31 the 15 W mode: 4 cores up to 1420.8 MHz, 2 of 4 GPU units, GPU up to 612 MHz | first milestone |
| A, 25 W mode | 8 cores up to 1497.6 MHz, 4 GPU units, GPU up to 408 MHz | which is faster within 25 W |
| B, near our clocks | A, with GPU, CPU and memory limited to the rates that SmallAIOS recorded | which software does more with the same chip |

A table is called "at equal clocks" only if the recorded GPU, memory and CPU
rates of both sides lie within 5 % of each other. Setting 0 is not that, and
its table says so. Setting A is not Linux's best on this chip: the 25 W mode
limits the GPU to 408 MHz of 918 MHz, and a host would probably be faster in
the standard MAXN mode, which is not run because it has no power budget.

Runs are attended. The script starts no host in the 40 W, MAXN or MAXN_SUPER
mode or in a mode it does not know, or when it cannot read the module's input
current. It stops a host when the chip reaches 85 °C, when the module draws
more than 25 W for 5 seconds, or when its input current passes 4.8 A.

Each result holds the rates of GPU, memory and CPU seen during the run, cores
and GPU units in use, the power mode, the highest chip temperature and signs of
throttling. What was not measured is marked so. Linux shows the memory's rate
only with root rights, which the script does not have: the owner starts a
logger beside it. Without it the memory rate is "not measured" and setting B
is not run.

## Expectations

These are the words of the change's design, decision 11, committed on
2026-12-30 (`7ac08be`), before any host ran on the board's Linux. They are
copied unchanged and will not be changed after a result.

> - **llama.cpp and vLLM on the GPU will very probably be clearly faster, most
>   of all with the prompt.** They keep the whole model on the GPU and work on
>   the prompt as a batch. We send one vector at a time and do attention, norms
>   and the rest on one CPU core.
> - Clocks explain only part of it. At 8.22 tokens/s we read about 5.8 GB of
>   weights per second, while memory at 665.6 MHz could give about 21 GB
>   (calculated).
> - On one CPU core the outcome is open.
> - vLLM will not show its strength with one request.
> - We should win on time from power-on and on size. A model of 0.7 GB makes
>   such fixed costs look large; with a bigger model they matter less.
>
> No expected rate for a host is stated: no trustworthy result for a model this
> small on this board was found.

**What was known when this page was written.** The design had these
expectations a day before the trial below. This page was written after the
trial. So the first expectation was no longer a guess when it was copied here:
the trial had already pointed the same way. No expectation was added, removed
or reworded because of the trial. The other four have nothing from the board
for or against them yet.

The 8.22 tokens/s in the second expectation is the bare board's run of
2026-12-30. The run of 2026-12-31 gave 8.49.

## A trial, not counted

On 2026-12-31 the script ran setup `llama-gpu-0-recorded` once on the board:
llama.cpp b8708 on the GPU, IBM's GGUF file, the recorded question, Linux as
found.

**It is a trial and no result**, because the spec wants the margin and the
expectations committed before the first counted run, and neither was. The
visit with the owner (task 2.4) had not been made either, and the memory's rate
was not measured, since no logger with root rights ran. The counted run was
made later the same day, from the start; it is in the section "First counted
run" below.

What the trial showed:

| Measure | Trial |
|---|---|
| Answer tokens | the 8 reference tokens in 6 of 6 requests |
| Answer rate, engine times, 5 requests after the warm-up | 17.66 tokens/s (17.61 to 17.72) |
| Prompt rate, engine times, the same 5 | 709 tokens/s (705 to 728) for 37 tokens |
| The same from the client's times | answer 17.70 tokens/s, prompt 674 tokens/s |
| First request (warm-up) | prompt 114 tokens/s, answer 17.52 tokens/s |
| Power mode | 15W: 4 cores at 1420.8 MHz, 2 of 4 GPU units |
| GPU clock | 306 MHz idle, 612 MHz under load |
| Memory clock | not measured |
| Module input | 5.06 V, at most 8.2 W |
| Chip temperature | 49.7 °C at most; no sign of throttling |
| Process start to first token | 4247 ms |

The file is
`docs/benchmarks/data/llm-hosts-orin-nx/trial-not-counted/llama-gpu-0-recorded.json`.
It lies apart from the result files, so that no table is made from it.

SmallAIOS on the bare board, one run of 2026-12-31 (page
`granite-orin-ga10b.md` on the branch `change/orin-ga10b-granite`, not merged
yet):

| SmallAIOS path | Prompt, tokens/s | Answer, tokens/s |
|---|---|---|
| Weight matrices on the GPU, the rest on one core | 10.66 | 8.49 |
| CPU alone, one core | 12.39 | 6.08 |

Its GPU ran at 306 MHz. Its memory was at 204 MHz after the first token and
at 665.6 MHz after the answer; the power controller chose both.

Set side by side, llama.cpp's answer rate in the trial is about 2.1 times ours
on the GPU path, and its prompt rate about 66 times. **Not at equal clocks, and
provisional:** both sides are single occasions, Linux ran the GPU at twice our
clock with half the units, and the answer has 7 steps. That is enough to say
which way it points, and not enough for a figure to quote.

## The visit of 2026-12-31

The owner was at the board for what was changed and for the counted run. Linux
was left in the mode it was found in.

**What `check` found at the first look** (15:40 UTC, before anything was
changed and before the trial; report and system files are in
`docs/benchmarks/data/llm-hosts-orin-nx/check-20261231T154000Z/`):

| Looked at | Found |
|---|---|
| L4T | 36.4.7 |
| Power mode | 15W, by the status file and by `nvpmodel -q` |
| Modes of this board | MAXN, 10W, 15W, 25W. No 40W and no MAXN_SUPER: the flash is not a "Super" one |
| Module input (`VDD_IN`) | 5.064 V, 1.016 A, so about 5.1 W idle |
| Memory rate | not measured: the logger did not run with root rights yet |
| Free disk | 17.5 GB |
| Free memory | 13,123 MB |
| Container runtime | version 29.4.2, with NVIDIA support |
| Pinned images | neither was on the board |
| CPU | 4 cores online, at 1420.8 MHz |
| GPU | 306 MHz idle, at most 612 MHz, 2 of 4 units in use |
| Chip temperature | 49.7 °C at most (`soc1-thermal`) |
| Signs of throttling | none: 3 event counters and 11 cooling states at 0 |

Every file the script looks for was there, and it read them without root
rights. **The label of the carrier board was not read.** The task asks for it,
so task 2.4 stays open until somebody reads it. What depends on the carrier
here is the voltage at the module's input, and that was measured: 5.06 V.

**The modes of this board**, from its `/etc/nvpmodel.conf` as read at the
visit. NVIDIA's notice in that file forbids copies, so the repository holds
only its headings, and the figures are given here:

| Mode | Number | Cores online | CPU at most | GPU at most | GPU units | Memory at most |
|---|---|---|---|---|---|---|
| MAXN | 0 | 8 | no limit | no limit | 4 (mask 240) | no limit |
| 10W | 1 | 4 | 1190.4 MHz | 612 MHz | 2 (mask 252) | 2133 MHz |
| 15W, the default | 2 | 4 | 1420.8 MHz | 612 MHz | 2 (mask 252) | no limit |
| 25W | 3 | 8 | 1497.6 MHz | 408 MHz | 4 (mask 240) | no limit |

So settings 0 and A are what this page said of them. That a mask of 252
means 2 of 4 units is read from the mask: one bit for each unit switched off.

**What was settled with the owner, and done:**

- Room on the disk. 17.5 GB were free and the script asks for 26 GB before
  the llama.cpp image is fetched. The owner removed the container runtime's
  build cache, which freed 20.65 GB. **That cannot be taken back.**
- The llama.cpp image was fetched by its checksum, and IBM's GGUF file with
  `curl`, into new directories of their own. The vLLM image was not fetched.
- The owner started the logger with root rights before the counted run.
- No package was installed, removed or upgraded: `/var/log/dpkg.log` has no
  entry dated 2026-12-31. The power mode was not changed.

**Checksums on the board** (task 2.5):

| Fetched | Checksum |
|---|---|
| llama.cpp image | the digest that `docker pull` printed is the pinned `sha256:8fa5df9a76d3ddce89ade0ae67822afdfac27a5fe3a9e5eff7b6dfd72cd34f6b`; 13,111,909,751 bytes unpacked |
| `granite-4.0-350m-bf16.gguf` | `sha256sum` on the board gave the pinned `431e956cac90a7e4d36a9b37bb086c413491c598bb51f90ada8e0c75d0219645` |

The script checked both again before it started the host, and would have
started nothing otherwise. What was typed and printed at the board is not in
a committed file; the result file shows that the script accepted both.

## First counted run: llama.cpp on the GPU, Linux as found

Setup `llama-gpu-0-recorded`, made on 2026-12-31 after `ad12081` was pushed,
with the script, the config and the reference of that commit: llama.cpp b8708,
IBM's GGUF file, the recorded question, the board in the 15 W mode it was found
in. One request to warm up, then 5 that count, one after the other.

| Measure | Counted run |
|---|---|
| Answer tokens | the 8 reference tokens in 6 of 6 requests; nothing differs, so nothing by rounding |
| Answer rate, engine times, 5 counted requests | 17.77 tokens/s (17.60 to 17.78), 7 steps each |
| Prompt rate, engine times, the same 5 | 710.21 tokens/s (708.01 to 728.93), 37 tokens each |
| The same from the client's times | answer 17.79 tokens/s (17.63 to 17.81), prompt 681.68 tokens/s (674.62 to 702.45) |
| First request (warm-up, not counted) | prompt 134.11 tokens/s, answer 15.92 tokens/s |
| Runs left out | none |
| Power mode | 15W: 4 cores online, 2 of 4 GPU units |
| GPU clock | 612 MHz at every look during the 5 counted requests; 306 MHz idle and at the start of the warm-up |
| Memory clock | 2133 MHz at every look, from the owner's logger |
| CPU clock | 1420.8 MHz at every look during the 5; 1113.6 MHz was also seen in the warm-up |
| GPU load | up to 999 of 1000 |
| Module input | 5.06 V, at most 1.59 A and 8.04 W; the limits are 4.8 A and 25 W |
| Chip temperature | 49.7 °C at most; the limit is 85 °C |
| Signs of throttling | none: no event counter and no cooling state rose |
| Limits passed, host stopped | no |
| Process start to first token | 2905 ms |

The file is `docs/benchmarks/data/llm-hosts-orin-nx/llama-gpu-0-recorded.json`.
The script looked 14 times in the 6 seconds the host ran; all 14 rows are in
the file.

The counted run agrees with the trial (17.66 and 709 tokens/s). It adds the
memory's rate, which the trial did not have.

## First table

Made by `python3 bench/scripts/llm_hosts.py tables` from the three result
files in `docs/benchmarks/data/llm-hosts-orin-nx/`, and copied here as it came
out. The script's test makes it again and compares it with this page.

<!-- tables: begin -->
### Recorded question, BF16, Linux as found

Not at equal clocks: GPU rate not measured on the bare board (CPU, 1 core); GPU: SmallAIOS 306 MHz, Linux 612 MHz; memory rate not measured on the bare board (CPU, 1 core); memory: SmallAIOS 204 to 665.6 MHz, Linux 2133 MHz; CPU rate not measured on the bare board (CPU, 1 core; GPU for the weight matrices, 1 core for the rest).
Any factor from this table is provisional: it rests on the 7 answer steps of the recorded question.

Rates in tokens/s: median (lowest to highest). Engine times are taken inside the engine, client times by the script over HTTP. The bare board's rates are the ones its kernel printed, checked against its counts and times. Runs: counted requests under Linux, boots on the bare board. Clocks: every rate seen at a look during the runs.

| System | Path | Engine: prompt | Engine: answer | Client: prompt | Client: answer | Runs | CPU cores / GPU units in use | GPU / memory / CPU, MHz | Marks |
|---|---|---|---|---|---|---|---|---|---|
| SmallAIOS c5e1849 | CPU, 1 core | 12.39 | 6.08 | none: no network driver | none: no network driver | 1 | 1 / not used | not measured / not measured / not measured | single run; provisional: 7 answer steps |
| SmallAIOS c5e1849 | GPU for the weight matrices, 1 core for the rest | 10.66 | 8.49 | none: no network driver | none: no network driver | 1 | 1 / 4 | 306 / 204, 665.6 / not measured | single run; provisional: 7 answer steps |
| llama.cpp b8708, CUDA 12.6, L4T r36.4 | GPU | 710.21 (708.01 to 728.93) | 17.77 (17.60 to 17.78) | 681.68 (674.62 to 702.45) | 17.79 (17.63 to 17.81) | 5 | 4 online / 2 | 612 / 2133 / 1420.8 | provisional: 7 answer steps |
<!-- tables: end -->

**Factors, llama.cpp against SmallAIOS, engine times.** Not at equal clocks,
and provisional: 7 answer steps, and one boot on our side.

| llama.cpp on the GPU against | Answer rate | Prompt rate |
|---|---|---|
| SmallAIOS, GPU for the weight matrices | 2.1 times (17.77 / 8.49) | 67 times (710.21 / 10.66) |
| SmallAIOS, CPU alone | 2.9 times (17.77 / 6.08) | 57 times (710.21 / 12.39) |

A factor from one boot and 7 steps says which way it points and roughly how
far. The second digit of the answer's factor is not to be relied on: the two
runs of SmallAIOS that exist, on two days and two commits, gave 8.22 and 8.49
tokens/s with the GPU.

How to read the table:

- **Single run.** Both rows of SmallAIOS come from one boot, that of
  2026-12-31 (`granite-orin-ga10b.md` on the branch `change/orin-ga10b-granite`;
  SmallAIOS at `c5e1849`). The spec wants 3 boots; task 3.5 makes them. The
  boot answered on the CPU alone first and then with the GPU, so the two rows
  are two answers of the same boot.
- **The run of 2026-12-30 is in no row.** Its log exists, outside the
  repository. It is no second boot of these rows: it ran an earlier commit
  (`c9d775a`), and after its timed answer, which was right, the kernel's GPU
  step failed and switched the board off. `serial` gives such a boot no speed
  with the GPU. Its figures, from that log: with the GPU 10.46 tokens/s for
  the prompt and 8.22 for the answer; on the CPU alone 12.39 and 6.12.
- **Clocks.** Every rate seen at a look is given. For llama.cpp those are the
  script's looks, one a second, during the 5 counted requests. For SmallAIOS
  with the GPU they are the kernel's last look before the answer (memory at
  204 MHz) and its first after it (665.6 MHz); the power controller chose both,
  and nothing says when between the two it changed. For the CPU's answer the
  kernel printed no rate. Its first look came after that answer, before the
  GPU was switched on, and showed the memory at 665.6 MHz; that is in the log
  and not in the table, because it is no look during the answer. The rate of
  SmallAIOS's core has never been measured (task 3.2).
- **Units in use.** Linux had 4 of 8 cores online and 2 of the GPU's 4 units
  (TPC) switched on, as its 15 W mode sets them. SmallAIOS works on one core;
  its log names all 4 units of the GPU. The log prints the core count for the
  CPU's answer ("on 1 core"); for the answer with the GPU it does not, and the
  figure is the setup's.
- **Twice the clock with half the units.** That Linux's 2 units at 612 MHz and
  our 4 at 306 MHz multiply to the same is chance. Memory and CPU rates differ
  by more.
- **Engine and client.** SmallAIOS has no client times: the bare board has no
  network driver. Its engine times are the kernel's own report. For llama.cpp
  the two kinds differ by less than 0.2 % for the answer and by 4 % for the
  prompt, which is about 2 ms of HTTP for 37 tokens.
- **Rounding.** The rates of SmallAIOS are the ones its kernel printed, and
  the ones on its own page (`granite-orin-ga10b.md`): 12.39, 6.08, 10.66 and
  8.49. `serial` checked each against the kernel's count and time. llama.cpp's
  rates are made from its counts and its milliseconds, which it gives with
  three decimal places, and rounded once.
- **What it does not show.** The software alone: see "What is not comparable".
  Setting B, near our clocks, is task 4.3.

The serial log itself is not in the repository. Its report lines are, in
`docs/benchmarks/data/llm-hosts-orin-nx/bare-board/`, with the checksum of the
whole log; `serial` gives the same result from either, but for the log's
checksum in it.

To make the result files of SmallAIOS and the table again:

```bash
cd docs/benchmarks/data/llm-hosts-orin-nx
mkdir /tmp/again && cp llama-gpu-0-recorded.json /tmp/again/
for s in cpu gpu; do
    python3 ../../../../bench/scripts/llm_hosts.py serial smallaios-$s-recorded \
        bare-board/2026-12-31-gpu-step10-run2.cut.log --version c5e1849 --out /tmp/again
done
python3 ../../../../bench/scripts/llm_hosts.py tables /tmp/again
```

## What is not comparable

- **Clocks.** In the trial Linux ran the GPU at up to 612 MHz with 2 of its 4
  units, and 4 CPU cores at 1420.8 MHz. SmallAIOS ran the GPU at 306 MHz; the
  rate of its core has never been recorded, and its memory's rate is not its
  own choice (204, 665.6 and 2133 MHz were all seen). Until setting B is run,
  no table shows the software alone.
- **How much runs on the GPU.** llama.cpp and vLLM keep the whole model there.
  SmallAIOS does only the products with weight matrices there. Embedding,
  norms, rotary positions, attention, activation, cache and the choice of each
  token run on one Cortex-A78AE core.
- **The prompt as a batch.** The hosts work on all 37 prompt tokens at once.
  SmallAIOS sends one vector at a time.
- **What the prompt time holds.** llama.cpp's and vLLM's prompt time includes
  choosing the first token; ours does not. The difference is expected to be
  small.
- **Where the clock is.** Our times are taken around the model alone, inside
  the kernel. A host has such times too, and client times over HTTP beside
  them. The bare board has no network, so it has no client times. A host with
  client times only is called "at least".
- **Warm-up.** A host gets one request that does not count; its first prompt
  was six times slower in the trial. SmallAIOS answers once in a boot, cold.
- **Seven steps.** Every factor from the recorded question rests on 7 answer
  steps and 37 prompt tokens and is called provisional. SmallAIOS's GPU path
  answers only this question today (task 3.4).
- **CPU data type.** At b8708 llama.cpp's CPU code has no fast path for BF16
  on ARM. Its CPU line is therefore also run with F16 weights, in a table of
  its own that is not set against our rate.
- **Many requests at once.** vLLM is built for that, and this comparison
  mostly does not use it. Where it is measured, the table says SmallAIOS has
  no counterpart.
- **Start time, memory and size.** They are measured by different means on the
  two sides. The page will name both and will not call a difference exact.
- **Energy.** Not a result unless a meter sits between plug and supply for
  both systems. The module's own sensor leaves out carrier, disk and fan, and
  the bare board does not read it.
- **A 350M model.** It is small. Fixed costs such as start time and size look
  large beside it, and nothing here says how good its answers are.

## Changes to the board, and the way back

The script changes nothing on the board and asks for no password. Whatever a
run needs is changed by the owner, or with the owner, from this list. `<user>`
is the account that runs the script.

| Change | Needed for | Command | Way back |
|---|---|---|---|
| Container runtime with NVIDIA support | both hosts | none: it was on the board at the first look | none |
| Right to start containers without a password. It is as strong as root | the script | none: the account had it at the first look. Elsewhere: `sudo usermod -aG docker <user>`, then log in again | none here. Elsewhere: `sudo gpasswd -d <user> docker` |
| Build cache of the container runtime removed, 20.65 GB. **Done on 2026-12-31** | room for the llama.cpp image | `docker builder prune -f` | **none: it cannot be taken back.** The runtime fills the cache again when an image is built on the board |
| Two new directories in the account's home: `smallaios-cmp` for the script and its results, `llm-models` for the model file. **Done on 2026-12-31** | the script, llama.cpp | `mkdir ~/smallaios-cmp ~/llm-models` | `rm -r` of both |
| Logger with root rights; it only reads | memory rate in every run | `sudo tegrastats --interval 1000 --logfile <file>` in a second terminal | Ctrl-C there, then `rm <file>` |
| llama.cpp image, 6.58 GB to download, 13.1 GB on the disk. **Done on 2026-12-31** | llama.cpp | `docker pull ghcr.io/nvidia-ai-iot/llama_cpp@sha256:8fa5df9a76d3ddce89ade0ae67822afdfac27a5fe3a9e5eff7b6dfd72cd34f6b` | `docker image rm` with the same name |
| vLLM image, 9.08 GB to download | vLLM | `docker pull ghcr.io/nvidia-ai-iot/vllm@sha256:817f0f940d2d9c9067d861d2118d7bf58c40873598f0c35e19c8516269ebc4bd` | `docker image rm` with the same name |
| Model files in a directory of their own, 0.7 GB each. **IBM's GGUF file: done on 2026-12-31** | each host | download the pinned files of `bench/configs/llm-hosts.json`; see below | `rm -r` of that directory |
| 25 W mode; may need a restart | settings A and B | `sudo nvpmodel -m 3` | `sudo nvpmodel -m 2` for the 15 W mode it was found in; may need a restart |
| Limits for GPU, CPU and memory rates | setting B | not settled; they are written here before that visit (task 4.3) | restart |

IBM's GGUF file, for llama.cpp:

```bash
curl -L -o granite-4.0-350m-bf16.gguf \
    https://huggingface.co/ibm-granite/granite-4.0-350m-GGUF/resolve/e9eb7109c8415b16669bb0a2207c151babc4d18a/granite-4.0-350m-bf16.gguf
sha256sum granite-4.0-350m-bf16.gguf   # 431e956c...0219645, as above
```

The script checks size and SHA-256 of image and files again before each start,
and starts nothing if one is not the pinned one.

The mode numbers are those of this board's `/etc/nvpmodel.conf`: 0 MAXN, 1 10W,
2 15W, 3 25W, with 2 as its default. They were read from a copy of that file
taken at the first look on 2026-12-31. Its headings are in the repository with
the report of that look, and its figures are in the section "The visit of
2026-12-31". `nvpmodel -q` shows the mode in use; note it before any change.

**No `apt upgrade`, and no upgrade of L4T.** It could replace the boot firmware
that SmallAIOS starts from. `jetson_clocks` is not used: Linux's own control of
its rates is part of "as delivered".

State after the visit of 2026-12-31. The first look found a container runtime
with NVIDIA support (version 29.4.2), the 15 W mode, no pinned image, and an
account that could start containers without a password already. Had the
runtime been missing, installing it would have been a change of L4T's packages
and a decision for the owner. Changed since: the build cache is gone for good;
the llama.cpp image (13.1 GB unpacked) and IBM's GGUF file are on the board in
the two new directories; the logger's file is there unless the owner has
deleted it. The
power mode is the 15 W mode it was found in, and no package changed. 25.0 GB
of disk were free at the counted run. The vLLM image needs more than that by
the script's rule (34 GB before it is fetched), so that is to settle before
task 4.4. After the last run the list is taken back, as far as it can be, and
`check` must show the mode and limits of the first look (task 4.7).
