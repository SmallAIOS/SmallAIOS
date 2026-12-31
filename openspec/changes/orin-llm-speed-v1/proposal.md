# Proposal

> Planning only; no code exists for this change. It follows step 10 of `orin-ga10b-compute-v1` (task 9.3, passed 2026-12-31) and the CPU answer of `orin-baremetal-llm-cpu-v1`.

## Why

Granite 4.0 350M answers on the bare Orin NX, on one CPU core and with its matrix products on the GPU. Both are slow for what the hardware can do: the GPU path answers at 8.49 tokens/s and takes the prompt at 10.66 tokens/s, slower than the CPU's 12.39. The owner wants this built up to much larger models, expects that doing it in Rust on the bare board can be faster, and wants the GPU. The owner also wants no destructive test and no risk to the chip.

The log of 2026-12-31 says where the time goes. Of the 4334 ms of the timed pass, about 1730 ms are the CPU's work beside the launches, and about 770 ms are the CPU's own operators. Only about 1320 ms are the kernels reading weights (inferred, not measured apart). So the first stages need no higher clock, no more power and no new hardware. What they gain is not known before the first of them has measured the parts.

## What Changes

- **A ladder of speed stages,** each with a logged starting value, an expected value with its basis, the same prompt and timers, and a check of the answer. A stage whose answer is not checked does not count.
- **Stage S0, measure:** timers for each part of a launch and for each kind of CPU operator, the CPU core's rate, the memory's rate at each answer.
- **Stages S1 to S3, the GPU path at today's clocks:** less CPU work beside each launch; several launches in one submit; a kernel that takes several prompt vectors in one pass over the weights.
- **Stage S4, the CPU's operators,** and **stage S5, more CPU cores** for the CPU-alone answer. S5 is tasks 5.3 and 5.4 of `orin-baremetal-llm-cpu-v1`; they stay there, and this change gives their place in the order and their figures. More cores draw more power, so S5 goes to the board only after the power measurement.
- **Stage S6, results stay on the GPU:** norm, activation, attention, cache, embedding and the choice of the token move to the GPU in five parts, until one token is one submit.
- **Rate stages R1 to R5, separate and later:** memory rate, then GPU clock, one change per attended run. None starts before the power of the present load has been measured with a meter. Each has a limit and a way back. Nothing is written to the board that outlasts a power cut: no fuses, no firmware flashing.
- **A rule that the GPU is never silently replaced by the CPU,** and that serial says where each kind of operator ran.
- **Speed figures in the definitions of `llm-host-comparison-v1`,** so that its comparison with llama.cpp and vLLM on the same board can judge them.
- **A section on larger models** (1B, 3B, about 20B on 16 GB): what must be true, as later work with open questions.
- **Tasks 10.1, 10.1a and 10.2 of `orin-ga10b-compute-v1` move here.** That change gets one pointer line and is otherwise not edited.

## Capabilities

### New Capabilities
- `llm-speed-stages`: how a change for speed is staged, measured and checked on a board, and what an answer must say about where its work ran.
- `tegra234-gpu-token-work`: how the work of a token reaches the Orin's GPU in fewer and larger pieces (several launches in a submit, several vectors in a launch, results that stay on the GPU), and how each piece is checked.
- `tegra234-rate-stages`: how clock and memory rates of the Orin are raised: after a power measurement, one change per attended run, with a limit and a way back.

### Modified Capabilities
<!-- none. `tegra234-gpu-compute` and `baremetal-llm-generation` are still deltas of their own changes and not in `openspec/specs/`. Where this change tightens or relaxes one of their requirements, design.md says so. -->

## Decisions for the owner

Each is explained in design.md, "Owner decisions".

| # | Decision | Recommendation |
|---|---|---|
| 1 | Buy a meter for the 19 V side | Yes. Needed before any rate stage and before more cores work on the board. S0 to S4 and S6 do not wait for it |
| 2 | The ceiling, now that the supply is 19 V 3.43 A (65 W, rated) | 25 W at the meter until the share of carrier, fan and stick is measured, because the module's input takes 5 A at most; then 25 W plus that share, never above 35 W |
| 3 | May the GPU run at 408 MHz before a meter exists, as `orin-ga10b-compute-v1` permits | No. Wait for the meter |
| 4 | Order of CPU and GPU work | GPU stages S1 to S3 first on the board; cores written on the PC meanwhile |
| 5 | More CPU cores before a meter exists | No. Written and run in QEMU now; on the board after the power measurement, one core at a time, attended. Never together with GPU launches |
| 6 | Fewer guard checks in the timed answer | Yes for the bands and the ring, once per token. The sign in each result row and the whole second pass stay |
| 7 | A stated error bound instead of equal bits for S6 kernels that cannot keep the CPU's order | Yes, with equal tokens and a bound written down before the run |
| 8 | Tasks 10.1, 10.1a, 10.2 move here, and five requirements of other changes are reworded there (design decision 12) | Yes |

## Impact

- **Code, when implemented:** `arch/nvidia/src/tegra234` (launch, finish, submits, timers), `arch/nvidia/gpu-kernels` (new kernels), `onnx-rt/src/model_loader` and `onnx-rt/src/ops` (operators, cache, boundary), `arch/aarch64` (reports, stage file, cores), `kernel/src/tegra234/bpmp.rs` (memory rate message), `docs/benchmarks`.
- **`orin-ga10b-compute-v1`:** loses tasks 10.1, 10.1a and 10.2 to this change. Five of its requirements are touched; design decision 12 lists them, and each is reworded in that change by its own update. In "Load stays within the power supply" only the supply's figure changes: 35 W, measurement first and one CPU core while the GPU works stay. Its `sources.md` gets the rows for the new rates.
- **`orin-baremetal-llm-cpu-v1`:** keeps tasks 5.3 and 5.4 (cores). Its rule that the other cores only compute stands. This change adds that the board run waits for the power measurement.
- **`llm-operator-contract-v1`:** owns the back-end boundary, the tolerances and quantised weights. S6's kernels are written so that they can stand behind its boundary, with bounds no wider than its tolerances; quantised GPU kernels are not in this change.
- **`llm-host-comparison-v1`:** owns the comparison, the longer question and the serial lines for CPU and memory rate. This change uses them and does not write them a second time.
- **Hardware:** many attended board runs; one meter; one visit under Linux for the share of the reading that is not the module's. A person who can cut the power is present at each run.
- **Non-goals:** quantised weights, tensor cores, an open assembler, models other than Granite 4.0 350M, Linux, unattended runs, anything that changes the board for longer than one boot.
