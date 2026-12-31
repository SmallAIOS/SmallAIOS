# Proposal

> Planning only; no code exists for this change. It follows step 10 of `orin-ga10b-compute-v1` (task 9.3, passed 2026-12-31) and the CPU answer of `orin-baremetal-llm-cpu-v1`.

## Why

Granite 4.0 350M answers on the bare Orin NX, on one CPU core and with its matrix products on the GPU. Both are slow for what the hardware can do: the GPU path answers at 8.49 tokens/s and takes the prompt at 10.66 tokens/s, slower than the CPU's 12.39. The owner wants this built up to much larger models, expects that doing it in Rust on the bare board can be faster, and wants the GPU. The owner also wants no destructive test and no risk to the chip.

The log of 2026-12-31 says where the time goes. Of the 4334 ms of the timed pass, about 1730 ms are the CPU's work beside the launches, and about 770 ms are the CPU's own operators. Only about 1320 ms are the kernels reading weights (inferred, not measured apart). So the first stages need no higher clock, no more power and no new hardware. What they gain is not known before the first of them has measured the parts.

On 2026-12-31 the owner decided: "I think we want to raise ours to match what we did on linux with llama". The same day llama.cpp was measured on the board's own Linux, in that Linux's default mode: GPU at 612 MHz with two of its four units, memory at 2133 MHz, CPU at 1420.8 MHz with four cores online, at most 8.04 W at the module's own sensor and 49.7 °C. SmallAIOS ran at 306 MHz, 204 to 665.6 MHz and an unrecorded CPU rate. A comparison at such different rates says little about the software. So this plan now raises SmallAIOS to the rates Linux ran at, and to nothing above them, before a meter exists, and says how that is done without risk to the chip.

## What Changes

- **A ladder of speed stages,** each with a logged starting value, an expected value with its basis, the same prompt and timers, and a check of the answer. A stage whose answer is not checked does not count.
- **Stage S0, measure:** timers for each part of a launch and for each kind of CPU operator, the CPU core's rate, the memory's rate at each answer.
- **Stages S1 to S3, the GPU path at today's clocks:** less CPU work beside each launch; several launches in one submit; a kernel that takes several prompt vectors in one pass over the weights.
- **Stage S4, the CPU's operators,** and **stage S5, more CPU cores** for the CPU-alone answer. S5 is tasks 5.3 and 5.4 of `orin-baremetal-llm-cpu-v1`; they stay there, and this change gives their place in the order and their figures. Up to four cores, which is what Linux had, go to the board once the module's sensor is read there; more than four wait for a meter.
- **Stage S6, results stay on the GPU:** norm, activation, attention, cache, embedding and the choice of the token move to the GPU in five parts, until one token is one submit.
- **Target stages T0 to T5, new with the decision of 2026-12-31:** read everything first and change nothing (T0); read the module's own power sensor on the bare board, which stands in for the meter (T1); then one clock for each attended run, up to the rate Linux ran at: memory held at 2133 MHz (T2), CPU at 1420.8 MHz (T3), the GPU first with two of its four units at today's clock and then to 612 MHz in steps (T4); then all three together for the comparison (T5). Each rate is set the way Linux sets it, read from Linux's and NVIDIA's sources for facts. Voltage, current and temperature are looked at four times a second, and the kernel falls back to the old rate by itself at a limit and then does no more work in that boot. If the sensor cannot be read, no clock is raised.
- **Stages above the target, R3 and R5, and the power measurement P0 with a meter:** memory at 3199 MHz, GPU clock at 918 MHz. Unchanged: none starts before a meter has read the present load. The first plan's R1, R2 and R4 are now T2 and steps of T4.
- **Nothing is written to the board that outlasts a power cut,** in any stage: no fuses, no firmware flashing, no stored setting. The first cold start after each stage checks it.
- **A note for `llm-host-comparison-v1`** (design decision 17): a new setting in which SmallAIOS is raised to Linux's rates, judged by that change's 5 % rule. That change is not edited here.
- **A rule that the GPU is never silently replaced by the CPU,** and that serial says where each kind of operator ran.
- **Speed figures in the definitions of `llm-host-comparison-v1`,** so that its comparison with llama.cpp and vLLM on the same board can judge them.
- **A section on larger models** (1B, 3B, about 20B on 16 GB): what must be true, as later work with open questions.
- **Tasks 10.1, 10.1a and 10.2 of `orin-ga10b-compute-v1` move here.** That change gets one pointer line and is otherwise not edited.

## Capabilities

### New Capabilities
- `llm-speed-stages`: how a change for speed is staged, measured and checked on a board, and what an answer must say about where its work ran.
- `tegra234-gpu-token-work`: how the work of a token reaches the Orin's GPU in fewer and larger pieces (several launches in a submit, several vectors in a launch, results that stay on the GPU), and how each piece is checked.
- `tegra234-rate-stages`: how GPU, memory and CPU rates of the Orin are raised: up to the rates measured under Linux after reading first, with the module's own sensor looked at and a fall back that needs nobody; above them only after a power measurement with a meter; one change per attended run, nothing that outlasts a power cut.

### Modified Capabilities
<!-- none. `tegra234-gpu-compute` and `baremetal-llm-generation` are still deltas of their own changes and not in `openspec/specs/`. Where this change tightens or relaxes one of their requirements, design.md says so. -->

## Decisions for the owner

Each is explained in design.md, "Owner decisions".

**Decided 2026-12-31:** raise SmallAIOS to the rates Linux ran at with llama.cpp. This replaces point 3 of the first plan (the GPU at 408 MHz only after a meter).

| # | Open decision | Recommendation |
|---|---|---|
| 1 | Buy a meter for the 19 V side | Yes, still. The target no longer waits for it; everything above the target does |
| 2 | The ceiling for stages above the target, with the supply at 19 V 3.43 A (65 W, rated) | 25 W at the meter until the share of carrier, fan and stick is measured, because the module's input takes 5 A at most; then 25 W plus that share, never above 35 W |
| 4 | Order of CPU and GPU work | GPU stages S1 to S3 first on the board, T0 at S0's visit; cores written on the PC meanwhile |
| 5 | More CPU cores | Up to 4, as Linux had, for the CPU-alone answer once the module's sensor is read; 5 to 8 only with a meter. Never together with GPU launches |
| 6 | Fewer guard checks in the timed answer | Yes for the bands and the ring, once per token. The sign in each result row and the whole second pass stay |
| 7 | A stated error bound instead of equal bits for S6 kernels that cannot keep the CPU's order | Yes, with equal tokens and a bound written down before the run |
| 8 | Tasks 10.1, 10.1a, 10.2 move here, and five requirements of other changes are reworded there (design decision 12) | Yes |
| 9 | Linux ran 612 MHz with two of the GPU's four units; we run four. Linux switches two off with one message to the power controller before the GPU starts. NVIDIA's name for what it sets has "fuse control" in it; no fuse is burnt as far as the sources say, and the board has always shown four units again afterwards. May we send it, and 612 MHz with how many? | Yes, that one message with Linux's value, first at 306 MHz; 612 MHz only with two. If it is refused or the GPU does not start with two, stay at 306 MHz with four and say so. Not four above 306 MHz before a meter |
| 10 | If the module's sensor cannot be read on the bare board, or only after changing pin settings | Then no clock is raised and no pin is changed; the question comes back |
| 11 | The limits: fall back at 12 W, 2.4 A, 3 W more in a step, 4.75 V or 70 °C; stop at 25 W, 4.8 A or 85 °C | Accept; the owner may set them lower |
| 12 | If the boot firmware leaves the CPU faster than 1420.8 MHz | Lower it to 1420.8 MHz for the comparison's runs, and record both |
| 13 | One working core beside the GPU, although Linux had four online | Keep the rule; four cores only for the CPU-alone answer |
| 14 | Is the comparison's setting B (Linux held down to our rates) still wanted | The new setting first; B stays optional |
| 15 | May the comparison's `check` read more under Linux, with root rights, changing nothing | Yes, at the next visit under Linux |
| 16 | The GPU's second clock (GPUSYS) is 918 MHz on the bare board; under Linux it was probably 612 MHz, but nobody read it | Leave it as it is, read it under Linux at the next visit, decide then |

## Impact

- **Code, when implemented:** `arch/nvidia/src/tegra234` (launch, finish, submits, timers), `arch/nvidia/gpu-kernels` (new kernels), `onnx-rt/src/model_loader` and `onnx-rt/src/ops` (operators, cache, boundary), `arch/aarch64` (reports, stage file, cores), `kernel/src/tegra234/bpmp.rs` and `gpu.rs` (the reading messages, the memory request, the limit of the GPC rate), a small reader for the module's power sensor and its I2C controller, the strap message for the GPU's units, the GPU start with two units, the CPU's rate register, the limits and the fall back, QEMU's stand-in for the power controller in `arch/aarch64/src/thermal_probe.rs`, `docs/benchmarks`.
- **`orin-ga10b-compute-v1`:** loses tasks 10.1, 10.1a and 10.2 to this change. Five of its requirements are touched; design decision 12 lists them, and each is reworded in that change by its own update. In "Load stays within the power supply" the supply's figure changes, and for rates up to the target the measurement asked for is Linux's reading together with the module's sensor on the bare board; 35 W, the meter above the target and one CPU core while the GPU works stay. Its limit of 408 MHz for the GPC clock becomes 612 MHz. Its `sources.md` gets the rows for the new messages and rates. Two GPU units are switched off by a message to the power controller and not by the GPU's PMU, so its rule of two PMU commands is not touched; its GPU start, which refuses any count but four today, must accept two.
- **`orin-baremetal-llm-cpu-v1`:** keeps tasks 5.3 and 5.4 (cores). Its rule that the other cores only compute stands. This change adds that the board run waits for the module's sensor up to four cores, and for a meter above four.
- **`llm-operator-contract-v1`:** owns the back-end boundary, the tolerances and quantised weights. S6's kernels are written so that they can stand behind its boundary, with bounds no wider than its tolerances; quantised GPU kernels are not in this change.
- **`llm-host-comparison-v1`:** owns the comparison, the longer question and the serial lines for CPU and memory rate. This change uses them and does not write them a second time. Its counted run of 2026-12-31 is the source of the target. It needs a new setting and six tasks, listed in design decision 17, by its own update.
- **Hardware:** many attended board runs, nine of them for the target (design decision 16); one meter, for what lies above the target; visits under Linux, reading only. A person who can cut the power is present at each run.
- **Non-goals:** quantised weights, tensor cores, an open assembler, models other than Granite 4.0 350M, Linux, unattended runs, any rate above what Linux ran at without a meter, anything that changes the board for longer than one boot.
