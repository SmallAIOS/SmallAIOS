# SmallAIOS beside other LLM hosts on the Orin NX: method and expectations

**OpenSpec change:** `llm-host-comparison-v1`, tasks 2.1 to 2.3
**Board:** Seeed reComputer J4012, Jetson Orin NX 16 GB on a J401 carrier, L4T 36.4.7
**Model:** `ibm-granite/granite-4.0-350m`, revision `bd8a1497065c0d6ba1ef19af6b0d2b14bacf71c2` (Apache-2.0), BF16 weights
**Written:** 2026-12-31, before the first counted run

**There is no counted result yet.** This page fixes how the comparison is
made, what makes a run count, and what we expect, so that none of it can be
bent to fit a result later. Tables follow when the runs are made (tasks 2.6 and
2.7 of the change).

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

Every rate is calculated by the script from counts and milliseconds. A rate
that an engine prints is not used: llama.cpp divides 8 tokens by the time of 7
steps, which is 14 % too much for this answer.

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
was not measured, since no logger with root rights ran. The counted run is
task 2.6, and it will be made again from the start.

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
| Right to start containers without a password, if missing. It is as strong as root | the script | `sudo usermod -aG docker <user>`, then log in again | `sudo gpasswd -d <user> docker` |
| Logger with root rights; it only reads | memory rate in every run | `sudo tegrastats --interval 1000 --logfile <file>` in a second terminal | Ctrl-C there, then `rm <file>` |
| llama.cpp image, 6.58 GB to download | llama.cpp | `docker pull ghcr.io/nvidia-ai-iot/llama_cpp@sha256:8fa5df9a76d3ddce89ade0ae67822afdfac27a5fe3a9e5eff7b6dfd72cd34f6b` | `docker image rm` with the same name |
| vLLM image, 9.08 GB to download | vLLM | `docker pull ghcr.io/nvidia-ai-iot/vllm@sha256:817f0f940d2d9c9067d861d2118d7bf58c40873598f0c35e19c8516269ebc4bd` | `docker image rm` with the same name |
| Model files in a directory of their own, 0.7 GB each | each host | download the pinned files of `bench/configs/llm-hosts.json`; see below | `rm -r` of that directory |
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
taken at the first look on 2026-12-31. The copy is not in the repository yet;
it comes with the report of task 2.4. `nvpmodel -q` shows the mode in use; note
it before any change.

**No `apt upgrade`, and no upgrade of L4T.** It could replace the boot firmware
that SmallAIOS starts from. `jetson_clocks` is not used: Linux's own control of
its rates is part of "as delivered".

State on 2026-12-31, as far as the files show it. The first look at the board
found a container runtime with NVIDIA support (version 29.4.2), the 15 W mode
and no pinned image. Had the runtime been missing, installing it would have been
a change of L4T's packages and a decision for the owner. For the trial the llama.cpp image (13.1 GB unpacked) and
IBM's GGUF file were on the board, and the script could start a container
without a password. Whether that right was there before is not recorded. The
power mode was not changed. Nothing here shows whether a package of L4T changed
when the image was fetched; task 2.5 checks that. After the last run the list
is taken back and `check` must show the mode and limits of the first look (task
4.7).
