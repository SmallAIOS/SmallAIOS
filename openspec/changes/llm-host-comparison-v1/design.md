# Design

## Context

The proposal has the reason. "G" is `origin/change/orin-ga10b-granite`, which is
not merged; the rest is `develop` at b5405c4. Nothing here was tried on the board.

**What there is to compare, 2026-12-30.** Granite 4.0 350M, BF16, the recorded
question with 37 prompt tokens and 7 answer steps, on a Seeed reComputer J4012
(Orin NX 16 GB, 19 V 2.34 A supply):

| SmallAIOS on the bare board | Prompt, tokens/s | Answer, tokens/s |
|---|---|---|
| CPU alone, one Cortex-A78AE core | 12.39 | 6.12 |
| Weight matrices on the GPU, the rest on one core | 10.46 | 8.22 |

GPU register 306 MHz, memory 665.6 MHz when looked at. These figures are in no
committed file yet: that is task 9.3 of `orin-ga10b-compute-v1`.

**Facts that shape the method**

- Our times are taken around the model alone. Choosing the token, text and output
  are outside (`arch/aarch64/src/llm.rs`, G). The bare board has no network driver.
- The first answer token comes from the prompt's logits. 7 text tokens and the end
  token are 8 tokens and 7 steps (`onnx-rt/src/llm/report.rs`, G).
- On the GPU, SmallAIOS answers only the recorded question (step 10, G). The CPU
  answers any `prompt.txt` up to 2000 bytes and 512 prompt tokens, with at most 128
  answer tokens.
- The memory's rate is not ours. Three values were seen, 204, 665.6 and 2133 MHz,
  and it rose by itself under steady load. The CPU's rate was never recorded.
- L4T 36.4.7 ran on this board on 2026-12-28 with 2 of 4 GPU units (TPC) and at
  most 612 MHz, although 918 MHz was available (G,
  `orin-ga10b-compute-v1/sources.md`). That fits its 10 W or 15 W mode, and a flash
  without the "Super" modes. Both are inferred; the first check reads them.
- `docs/jetson-quickstart.md` advises `nvpmodel -m 0` for any Orin, and
  `bench/configs/` for the Orin Nano. On a "Super" flash of an Orin NX that is
  MAXN_SUPER, which Seeed warns can damage the module on its J401 carrier.

## Goals / Non-Goals

**Goals:** an honest answer to "how does it compare on the same hardware", useful
after one evening, and repeatable when SmallAIOS gets faster.

**Non-Goals:**

- A ranking of third-party hosts, or tuning them beyond their documented options.
- A SmallAIOS container under L4T. It would run Granite on the CPU only, needs a
  new image, and the owner wants the bare board. It can become a later control.
- HTTP on the bare board: that needs PCIe and network drivers, a change of its own.
- CI on the board.

## Decisions

### 1. llama.cpp first, vLLM second

llama.cpp is nearest to what we do: one request, small, BF16, GPU or CPU alone, and
its server gives times from inside and to a client for the same request. vLLM was
named by the owner and comes second: it is bigger, and built for many requests at
once, which this comparison mostly does not use.

| Host | Pinned | Download |
|---|---|---|
| llama.cpp b8708, CUDA 12.6, L4T r36.4 | `ghcr.io/nvidia-ai-iot/llama_cpp@sha256:8fa5df9a76d3ddce89ade0ae67822afdfac27a5fe3a9e5eff7b6dfd72cd34f6b` | 6.58 GB |
| vLLM 0.19.0, CUDA 12.6, L4T r36.4 | `ghcr.io/nvidia-ai-iot/vllm@sha256:817f0f940d2d9c9067d861d2118d7bf58c40873598f0c35e19c8516269ebc4bd` | 9.08 GB |

Both checksums were read from the registry on 2026-12-30. b8708 is the newest
numbered r36.4 image of llama.cpp with CUDA 12.6, the version that belongs to L4T
36.4; newer ones (b8966, b9066) use 12.9. vLLM 0.19.0 lists this model's class
(`GraniteMoeHybridForCausalLM`) in its source. No run of Granite 350M
with either on an Orin NX was found, so either may fail.

Left out: Ollama (runners of llama.cpp's kind, less control over the test), MLC (no
Granite), TensorRT-LLM (its Jetson branch is frozen), SGLang (its Jetson image is
too old for this model). transformers only makes reference tokens.

### 2. The weights

SmallAIOS and vLLM read IBM's safetensors, revision
`bd8a1497065c0d6ba1ef19af6b0d2b14bacf71c2`. llama.cpp needs GGUF. IBM publishes
`granite-4.0-350m-bf16.gguf` (708,439,456 bytes, SHA-256 `431e956cac90a7e4d36a9b37bb086c413491c598bb51f90ada8e0c75d0219645`,
repository revision `e9eb7109c8415b16669bb0a2207c151babc4d18a`). Its page does not
settle which revision it was made from. So on the PC we convert our pinned revision
with llama.cpp's converter and compare the checksums of the tensors. If they
differ, our own conversion is used.

### 3. Two questions

| Question | Prompt | Answer | For |
|---|---|---|---|
| Recorded | 37 tokens | 8 tokens, 7 steps | is it right; all engines, first milestone |
| Longer | 300 to 512 tokens, chat template included, question at most 2000 bytes | cut at 128 tokens, 127 steps | steady rates |

The longer question is chosen so that its reference answer goes past 128 tokens.
Then no engine has to ignore the end token, for which the bare board has no option.
SmallAIOS's CPU answers it with `prompt.txt` as it is. SmallAIOS's GPU does not,
and the cell says "not possible yet". No task there changes that today, so task 3.4
agrees on one: the longer question becomes a second recorded one, with its
reference tokens built in. This change does not loosen that safety rule. Until
then every GPU factor comes from 7 steps and is called provisional.

The reference is made with float32 activations. Hosts calculate in 16 bits in
places, so an answer may leave the reference through rounding alone. Hence the
rules in the spec: exact for the recorded question, position of the first
difference for the longer one.

One exception keeps rounding from removing a host. If the first other token is the
reference's second choice, and the two logits are closer than a margin, the setup is
marked "differs by rounding" and keeps its speed. The margin is fixed before the
runs: twice the largest change of a logit when the reference is calculated on the PC
with bfloat16 instead of float32 activations. For the first token of the recorded
question the two are 7.0 apart (`reference.json`); the other steps are not recorded.
A further run with `--dtype float32` on vLLM then shows whether rounding was the
cause, in a table of its own.

### 4. What is measured, and by whom

One client in the script (Python standard library) sends token ids to the host at
127.0.0.1 and takes times at each streamed token.

| System | Engine times | Client times |
|---|---|---|
| SmallAIOS, bare board | its serial report | none |
| llama.cpp | `timings` of `/completion` | same request |
| vLLM | `/metrics`, difference before and after the request | `/v1/completions`, token ids returned |

vLLM 0.19.0 adds up `vllm:request_prefill_time_seconds` (scheduled to first token)
and `vllm:request_decode_time_seconds` (first to last token) from times taken in its
engine process (`v1/metrics/stats.py`, `loggers.py`). With one request at a time the
difference belongs to that request. If they are missing or do not fit the client's
times, only client times remain, and vLLM's rates are then called "at least": they
contain its server.

llama.cpp and vLLM have both kinds, so they show how much HTTP adds. `llama-bench` is
no main source: it uses made-up tokens, so nothing proves that its answer is right.

Two traps, read in llama.cpp's source at b8708:

- **Its own answer rate is too high for short answers.** The clock starts at the
  first token, but that token is counted (`server-context.cpp:2878-2886`, `:336`).
  For 8 tokens that is 8/7, 14 % too much. The script uses counts and
  milliseconds, never `predicted_per_second`.
- **Its prompt time holds the choice of the first token,** as vLLM's does; ours does
  not. The difference is expected to be small and is named on the page.

Options for one request at a time: context 1024, one slot, `cache_prompt` false; vLLM with
`--dtype bfloat16 --max-model-len 1024 --max-num-seqs 1
--gpu-memory-utilization 0.4 --no-enable-prefix-caching`, and `--enforce-eager`
only if it does not start without. The options used are in each result.

### 5. The CPU line needs care

- `-ngl 0` alone still lets a CUDA build send large prompt products to the GPU. The
  CPU runs use `--device none --no-op-offload`, and the GPU's load must stay 0.
- At b8708 the CPU code for BF16 has fast paths for x86, RISC-V and Power and none
  for ARM (`vec.cpp`, `sgemm.cpp`). It would probably be slow for a reason that is
  no achievement of ours. So the CPU line also runs with F16, made from the BF16
  file with llama.cpp's own tool. That is another data type, so it has a table of its
  own, and the page says why it is there.
- One thread is set against our one core. All cores are shown as Linux's best.

### 6. Three power settings, all at or below 25 W

| Setting | Linux side | Answers |
|---|---|---|
| 0, as found | nothing changed, if that is the 10 W, 15 W or 25 W mode | first milestone |
| A, 25 W mode | 8 cores up to 1497.6 MHz, 4 TPC, GPU up to 408 MHz, memory up to 3200 MHz | which is faster within 25 W |
| B, near our clocks | A, with the GPU limited to 306 MHz, CPU and memory limited to the rates that SmallAIOS recorded | which software does more with the same chip |

SmallAIOS is the same in all three: it takes the rates it finds. The page says
that A mostly compares clocks as well as software, and that B is as near as we get.
Limiting the GPU through devfreq should work. Holding the memory at 665.6 MHz is
not confirmed; if it fails, the table is called "near" and says so. For B the bare
board must also tell its CPU rate, from the cycle counter against the timer.

A change to 4 TPC may need a restart. `jetson_clocks` is not used: Linux's own
control of rates is part of "as delivered", and leaving it alone keeps the mode
reversible.

**A is not Linux's best on this chip.** The standard MAXN mode allows 918 MHz for the
GPU and 1984 MHz for the CPU. Seeed's warning names only MAXN_SUPER; leaving out
standard MAXN too is our caution, because that mode has no power budget. The page
says so beside the factor, since it favours SmallAIOS. That mode can follow if the
owner wants it and measured power allows it.

**B may not work for the CPU.** It cannot pass 1497.6 MHz, and the rate that the boot
firmware leaves for SmallAIOS is unknown. If that is higher, the CPU table is called
"near", has both rates in its heading, and says that the difference favours
SmallAIOS. So the bare board's rates (tasks 3.2 and 3.5) come before the visit for B.

**0 is no neutral start.** If L4T still runs 2 TPC at up to 612 MHz, units times clock
equal our 4 TPC at 306 MHz, but only by chance: memory and CPU rates differ. The
first table says "not at equal clocks".

### 7. Load and power

Two limits count. The supply gives 44.5 W, and our own GPU work is planned for at
most 35 W of it. The module's input takes at most 5 A: NVIDIA says so in its forum
for the Orin NX, and its data sheet is reported to list it as an absolute maximum.
On a carrier that feeds 5 V that is about 25 W. The J401B, a sibling of this carrier,
feeds 5.09 V by its schematic; for ours that is inferred, and `check` reads it.

So the host stops above 4.8 A, or above 25 W for 5 seconds. At 5 V the first comes at
24 W. NVIDIA's guide for this L4T line has the module slow itself down at 25 W on
average and at 30 W for a moment, so our limits lie at or below its own. The module's
sensor (`VDD_IN`) leaves out carrier, disk, fan and losses; even with 10 W for those,
an assumption, the sum stays at 35 W.

The script reads voltage, current and temperature every second from files that need
no root rights (to be confirmed in task 2.4). If it cannot read the current, it
starts no host.

**The memory's rate needs root rights.** Linux shows it only in debugfs, and
`tegrastats` without root leaves it out. So the owner starts a logger in a second
terminal, `sudo tegrastats --interval 1000 --logfile <file>`. It only reads. The
script reads that file and never calls sudo. If the rate is not in it, it is "not
measured", and setting B is not run: without it equal clocks cannot be shown.

Energy is no result of this change unless the owner has a meter between plug and
supply, for both systems. The onboard sensor has no counterpart on our side and may
read far below the true draw. With a meter: runs of at least 60 s, idle subtracted,
joules per token.

### 8. The script and its files

`bench/scripts/llm_hosts.py`, Python 3.10, standard library only:

- `check`: reads L4T version, power mode and list of modes, rates, voltage and
  current of `VDD_IN`, the logger's file, free disk, free memory, container runtime,
  image and model checksums. Changes nothing.
- `run <setup>`: `check`, start, warm-up, repeats, stop. One JSON file per setup.
- `serial <log>`: makes the same JSON from a serial log of the bare board.
- `tables <directory>`: makes the tables of the page.

Pins, options and setups are in `bench/configs/llm-hosts.json`; prompt ids and
references come from the fixtures. Results go to
`docs/benchmarks/data/llm-hosts-orin-nx/`. A test runs the script with a made-up
host and recorded system files, so CI needs no board, GPU or container.

The host gets the model directory read-only, listens on 127.0.0.1 only, and is told
to send no usage data and to load nothing. vLLM's own statistics stay on, since
`/metrics` needs them. The script stops only the container that
it started.

### 9. What changes on the owner's board

| Change | Needed for | Taken back by |
|---|---|---|
| Container runtime with NVIDIA support, if missing | both hosts | removing the packages |
| Right to start containers without a password, if missing. It is as strong as root | the script | removing the user from the group |
| Logger with root rights, reads only | memory rate in all runs | ending it, deleting its file |
| Image and models: about 26 GB free for llama.cpp, 34 GB for vLLM | each host | removing image and model directory |
| 25 W mode, perhaps a restart | A, B | the mode noted before, perhaps a restart |
| Limits for GPU, memory and CPU | B | restart |

The disk figures are three times the download plus 6 GB for models and reserve, not
measured. Commands go into the page's setup section and are run by the owner or
with the owner. **No `apt upgrade`:** it could replace the L4T release and the boot
firmware that SmallAIOS starts from.

### 10. Start time and size

Process start to first token is timed by the script. Power-on to first token is
timed by the person at the board with the same stopwatch for both: for Linux,
power-on to login screen plus process start to first token, without the typing in
between. That is good to about a second, and the difference will be far more.

Sizes: our boot image (3.0 MB with GPU and LLM, G) against the unpacked container
image, with the L4T system below it on a line of its own. Memory: our heap and
weights against the fall in free memory under Linux. The page says these are not
measured alike. vLLM reserves the share that we set (0.4, about 6 GB) whatever the
model needs. So its line has the weights from its start log, the KV cache calculated
for 1024 tokens, and the reserve apart, marked as our setting. The KV cache in its
log is no measure: it is what is left of the reserve.

### 11. Expectations, before the first run

These go to the page first. The runs may prove them wrong.

- **llama.cpp and vLLM on the GPU will very probably be clearly faster, most of all
  with the prompt.** They keep the whole model on the GPU and work on the prompt as
  a batch. We send one vector at a time and do attention, norms and the rest on one
  CPU core.
- Clocks explain only part of it. At 8.22 tokens/s we read about 5.8 GB of weights
  per second, while memory at 665.6 MHz could give about 21 GB (calculated).
- On one CPU core the outcome is open.
- vLLM will not show its strength with one request.
- We should win on time from power-on and on size. A model of 0.7 GB makes such
  fixed costs look large; with a bigger model they matter less.

No expected rate for a host is stated: no trustworthy result for a model this small
on this board was found.

## Risks / Trade-offs

- **L4T 36.4.7 has a known fault where the GPU cannot get memory** → 0.7 GB may
  work. If not, try llama.cpp's unified memory option once, and name it in the
  result. If that fails, record the failure and ask the owner. An upgrade to 36.5
  is not part of this change, since it may replace the boot firmware.
- **The host image does not start on this release or with this model** → that is a
  result too. After one evening without success, go on to the other host.
- **Memory rate moves during our run** → every rate seen is recorded; no "equal
  clocks" for such a run.
- **7 steps are too few for our GPU figure** → marked, with at least 3 boots, until
  the longer question works there (task 3.4). The summary calls the factor provisional.
- **Reads as a contest we lose** → the summary names the factor first. The value is
  a fixed line to measure our own progress against.
- **Pins grow old** → a new version is a new row, never a replacement.

## Open Questions

- Which carrier and flash does the board have, and how much disk is free? `check`
  and the label tell; the limits hold either way.
- Will there be a power meter? Without one, energy stays "not measured".
