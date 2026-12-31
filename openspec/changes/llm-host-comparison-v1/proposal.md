# Proposal

## Why

SmallAIOS answers with Granite 4.0 350M on the bare Orin NX, but nobody knows how
that compares with the programs people normally use to serve a language model. The
owner wants the comparison with vLLM or another third-party host on the same
board. No existing change or spec covers it, and done carelessly it would compare
clock rates, data types or ways of counting instead of the systems.

## What Changes

- A written method for comparing SmallAIOS with other LLM hosts on one board: same
  weights, same prompt tokens, greedy choice, answers checked token by token, one
  definition of each speed, clocks and power state recorded with every run.
- One script for the Linux side. It checks the board without changing it, starts a
  pinned host, measures, and writes a result file. It changes no clocks or power
  mode and installs nothing.
- First host: **llama.cpp** with CUDA, on the GPU and on the CPU alone. Second:
  **vLLM** in NVIDIA's Jetson container.
- A longer reference question beside the recorded one, whose 7 answer steps are
  too few for a steady rate.
- Lines on serial with the CPU's core rate and the memory's rate at each answer on
  the bare board. Without them no CPU comparison at equal clocks is possible.
- A result page in `docs/benchmarks/` with result files, expectations written down
  before the runs, and what the numbers do not show.
- A first milestone of one evening: llama.cpp, the recorded question, the board's
  power mode as it is found.

Not in this change: making SmallAIOS faster, raising its clocks, a longer question
on its GPU path, HTTP on the bare board, SmallAIOS as a container under Linux, or
an upgrade of the board's Linux.

## Capabilities

### New Capabilities
- `llm-engine-comparison`: how SmallAIOS is compared with other LLM engines on the
  same hardware, what makes a run count, what is recorded, and how it is reported

### Modified Capabilities

None. `coverage-benchmarks` covers criterion runs on the build host with a
regression limit; this is an attended run on a board and stays apart.

## Impact

- New: `bench/scripts/llm_hosts.py`, `bench/configs/llm-hosts.json`, a test for the
  script in CI, `docs/benchmarks/llm-hosts-orin-nx.md` with its result files
- Extended: `tools/llm-fixtures/granite_reference.py` and its fixtures (one more
  question), the speed report in `arch/aarch64/src/llm.rs` (core and
  memory rate), `bench/configs/HARDWARE-SETUP.md` (an entry for this board),
  `bench/configs/jetson.env` and `docs/jetson-quickstart.md` (their advice on power
  modes), `CLAUDE.md` (change table and roadmap)
- No new dependency of any crate. Third-party hosts run only on the test bench and
  are never part of SmallAIOS, its images or CI
- The owner's board: downloads of 7.3 GB for the first host and 9.8 GB for the
  second, models included, and for some runs another power mode. Each is the
  owner's choice
- Uses results of `orin-baremetal-llm-cpu-v1` and `orin-ga10b-compute-v1` (task
  9.3, not recorded yet). Those changes keep all work on speed.
  `llm-operator-contract-v1` 7.1 keeps the benchmark entry point for kernels
