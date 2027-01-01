# Proposal

> Planned on 2026-12-31. Since then stages T0 and T1 are built and T0 has run on the board (V1, 2027-01-01, `docs/benchmarks/granite-orin-speed.md`); T2 to T5 are built for tests only. tasks.md says what is done. It follows step 10 of `orin-ga10b-compute-v1` (task 9.3, passed 2026-12-31) and the CPU answer of `orin-baremetal-llm-cpu-v1`.

## Why

Granite 4.0 350M answers on the bare Orin NX, on one CPU core and with its matrix products on the GPU. Both are slow for what the hardware can do: the GPU path answers at 8.49 tokens/s and takes the prompt at 10.66 tokens/s, slower than the CPU's 12.39. The owner wants this built up to much larger models, expects that doing it in Rust on the bare board can be faster, and wants the GPU. The owner also wants no destructive test and no risk to the chip.

The log of 2026-12-31 says where the time goes. Of the 4334 ms of the timed pass, about 1730 ms are the CPU's work beside the launches, and about 770 ms are the CPU's own operators. Only about 1320 ms are the kernels reading weights (inferred, not measured apart). So the first stages need no higher clock, no more power and no new hardware. What they gain is not known before the first of them has measured the parts.

On 2026-12-31 the owner decided: "I think we want to raise ours to match what we did on linux with llama". The same day llama.cpp was measured on the board's own Linux, in that Linux's default mode: GPU at 612 MHz with two of its four units, memory at 2133 MHz, CPU at 1420.8 MHz with four cores online, at most 8.04 W at the module's own sensor and 49.7 °C. SmallAIOS ran at 306 MHz, 204 to 665.6 MHz and an unrecorded CPU rate. A comparison at such different rates says little about the software. So this plan now raises SmallAIOS to the rates Linux ran at, and says how that is done without risk to the chip.

The same day the owner answered the plan's question about the GPU's units: "yes you can send two fo fhte 4 units but would liek to get to the full performance within safe power limits to compare." So the one message that switches two of the GPU's four units off may be sent, within the limits listed below, and the plan gets a second part: after the like-for-like comparison, SmallAIOS goes on to full performance and that is compared too. There is no meter for the 19 V side yet. The plan therefore takes "full performance within safe power limits" to mean the highest power mode for which NVIDIA states a power budget for this module, the 25W mode, whose budget is the module's own 25 W: all four GPU units at 408 MHz, the CPU at 1497.6 MHz, eight cores, the memory at up to 3199 MHz. NVIDIA calls the one mode above it, MAXN, "an unconstrained power mode"; it is not planned. Every limit that protects the module is read by the module's own sensor, so these stages do not wait for a meter. They wait for a reading under Linux in that mode.

## What Changes

- **A ladder of speed stages,** each with a logged starting value, an expected value with its basis, the same prompt and timers, and a check of the answer. A stage whose answer is not checked does not count.
- **Stage S0, measure:** timers for each part of a launch and for each kind of CPU operator, the CPU core's rate, the memory's rate at each answer.
- **Stages S1 to S3, the GPU path at today's clocks:** less CPU work beside each launch; several launches in one submit; a kernel that takes several prompt vectors in one pass over the weights.
- **Stage S4, the CPU's operators,** and **stage S5, more CPU cores** for the CPU-alone answer. S5 is tasks 5.3 and 5.4 of `orin-baremetal-llm-cpu-v1`; they stay there, and this change gives their place in the order and their figures. Up to four cores, which is what Linux had, go to the board once the module's sensor is read there; more than four are stage F5.
- **Stage S6, results stay on the GPU:** norm, activation, attention, cache, embedding and the choice of the token move to the GPU in five parts, until one token is one submit.
- **Target stages T0 to T5, new with the decision of 2026-12-31:** read everything first and change nothing (T0); read the module's own power sensor on the bare board, which stands in for the meter (T1); then one clock for each attended run, up to the rate Linux ran at: memory held at 2133 MHz (T2), CPU at 1420.8 MHz (T3), the GPU first with two of its four units at today's clock and then to 612 MHz in steps (T4); then all three together for the comparison (T5). Each rate is set the way Linux sets it, read from Linux's and NVIDIA's sources for facts. Voltage, current and temperature are looked at four times a second, and the kernel falls back to the old rate by itself at a limit and then does no more work in that boot. If the sensor cannot be read, no clock is raised.
- **Full-performance stages F0 to F5, new with the owner's answer of 2026-12-31, after T5:** first Linux is read in its 25W mode with the same model and question, on the GPU and on the CPU alone with 8 threads (F0; the owner switches the mode with `sudo` and back). Then, one for each attended boot and only up to what Linux was seen at there: the CPU at 1497.6 MHz (F1), the GPU with all four units at 408 MHz and no strap message (F2), the memory at up to 3199 MHz (F3, which was R3), all three together for the comparison (F4), and the CPU-alone answer on five to eight cores (F5). The fall back comes at 20 W at the module's sensor or lower; the stop stays at the module's 25 W. Without the reading under Linux none of them is offered.
- **The power measurement P0 with a meter, and R5:** a meter is no longer a condition for anything up to the 25W mode's rates. It is still wanted for the carrier's share and the supply's margin, which the module's sensor cannot see, and it stays a condition for R5, which is now everything above the 25W mode (NVIDIA's unconstrained MAXN: 918 MHz with four units, 1984 MHz). R5 has no board task in this change and is offered by no image of it. The first plan's R1, R2 and R4 are now T2 and steps of T4.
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
- `tegra234-rate-stages`: how GPU, memory and CPU rates of the Orin are raised: up to the rates measured under Linux after reading first, with the module's own sensor looked at and a fall back that needs nobody; then up to the rates of the highest power mode with a stated budget, once Linux was measured in it; above that only after a power measurement with a meter and a decision by name; one change per attended run, nothing that outlasts a power cut.

### Modified Capabilities
<!-- none. `tegra234-gpu-compute` and `baremetal-llm-generation` are still deltas of their own changes and not in `openspec/specs/`. Where this change tightens or relaxes one of their requirements, design.md says so. -->

## Decisions for the owner

Each is explained in design.md, "Owner decisions".

**Decided 2026-12-31:** raise SmallAIOS to the rates Linux ran at with llama.cpp. This replaces point 3 of the first plan (the GPU at 408 MHz only after a meter).

**Decided 2026-12-31, point 9.** Asked "May SmallAIOS send that one message to the power firmware to switch off two of the GPU's four units, tried first at 306 MHz?", the owner answered: "yes you can send two fo fhte 4 units but would liek to get to the full performance within safe power limits to compare." The yes has these limits and no wider ones:

- one message to the power controller (message 68, "set a strap"), one id (3) and one value (0xC, two of the four units off), as Linux sends them in its 15W mode;
- only before the GPU's power is switched on (on the board the power controller reports it as on at every start, so held to the letter the strap is never sent: point 22);
- first at 306 MHz, with every result compared, before any clock is raised with two units;
- the cold start afterwards must show four units again; if it does not, nothing further runs and the owner is told;
- if the firmware refuses, or the GPU does not show two units, the GPU is not started in that boot and the question comes back;
- no fuse, nothing stored, no other id or value.

Tasks 8.4 and 12.1 will show what the firmware says of the message and the checked source lines. If either speaks against it, the question returns to the owner before the board run (task 12.2).

**Wished 2026-12-31:** full performance within safe power limits, to compare. Planned as stages F0 to F5; points 17 to 21 ask what the plan needs to know for it.

| # | Open decision, as a question | Recommendation |
|---|---|---|
| 1 | Will you buy a meter for the 19 V side? | Yes, still. Nothing up to the 25W mode's rates waits for it. It gives the carrier's share and the supply's margin, and R5 needs it |
| 2 | Which ceiling at the meter, once there is one, with the supply at 19 V 3.43 A (65 W, rated)? | 25 W at the meter until the share of carrier, fan and stick is measured, because the module's input takes 5 A at most; then 25 W plus that share, never above 35 W |
| 4 | CPU or GPU work first? | GPU stages S1 to S3 first on the board, T0 at S0's visit; cores written on the PC meanwhile |
| 5 | More CPU cores? | Up to 4, as Linux had, for the CPU-alone answer once the module's sensor is read; 5 to 8 as stage F5, after Linux was read with 8 busy cores. Never together with GPU launches |
| 6 | Fewer guard checks in the timed answer? | Yes for the bands and the ring, once per token. The sign in each result row and the whole second pass stay |
| 7 | A stated error bound instead of equal bits for S6 kernels that cannot keep the CPU's order? | Yes, with equal tokens and a bound written down before the run |
| 8 | May tasks 10.1, 10.1a, 10.2 move here, and five requirements of other changes be reworded there (design decision 12)? | Yes |
| 9 | *(Answered yes on 2026-12-31, above.)* | |
| 10 | What if the module's sensor cannot be read on the bare board, or only after changing pin settings? | Then no clock is raised and no pin is changed; the question comes back |
| 11 | Do you accept the limits of the target stages: fall back at 12 W, 2.4 A, 3 W more in a step, 4.75 V or 70 °C; stop at 25 W, 4.8 A or 85 °C? | Accept; you may set them lower |
| 12 | The boot firmware leaves the CPU faster than 1420.8 MHz: V1 read 1984 MHz on 2027-01-01. What then? | Lower it to 1420.8 MHz for the comparison's runs, and record both |
| 13 | One working core beside the GPU, although Linux had four online (eight in its 25W mode)? | Keep the rule; more cores only for the CPU-alone answer |
| 14 | Is the comparison's setting B (Linux held down to our rates) still wanted? | The new settings first; B stays optional |
| 15 | May the comparison's `check` read more under Linux, with root rights, changing nothing? | Yes, at the next visit under Linux |
| 16 | The GPU's second clock (GPUSYS) is 918 MHz on the bare board; under Linux it was probably 612 MHz, but nobody read it. Leave it? | Leave it as it is, read it under Linux at the next visit, decide then |
| 17 | Is "full performance within safe power limits" the 25W mode: four GPU units at 408 MHz, CPU 1497.6 MHz, eight cores for the CPU-alone answer, memory up to 3199 MHz? It is the highest mode for which NVIDIA states a power budget, and less than the most the chip can do | Yes (design decision 18) |
| 18 | Will you switch Linux to its 25W mode for one visit (`sudo nvpmodel -m 3`, afterwards `sudo nvpmodel -m 2`; either may ask for a restart), so that its power is read there first, on the GPU and with 8 busy cores? | Yes, and early: every F stage waits for it |
| 19 | Do you accept the limits of the full-performance stages: fall back at the lower of 20 W or 4.0 A and one and a half times Linux's reading in that mode, at a rise above Linux's (5 W at most), at 4.75 V or 70 °C; stop unchanged at 25 W, 4.8 A or 85 °C? | Accept; you may set them lower |
| 20 | May the memory be held at 3199 MHz, if Linux is seen there in the 25W mode? One report, of another board, tells of a power controller that hung in memory training | Yes, in a visit of its own, only at a rate Linux was seen at here, with a check that the power controller still answers |
| 21 | After that, do you want MAXN's rates as well (918 MHz with four units, 1984 MHz)? NVIDIA gives that mode no power budget | Not now. Ask again after F4 with its readings; then only with a meter and a reading under Linux in MAXN. Never 1173 MHz |
| 22 | The GPU's power already reads "on" when our kernel starts, so "only before the GPU's power is on" means the strap is never sent. May it go while the power reads "on", before our kernel asks for the power and before any GPU clock is switched on? Linux sends it in that order, but to a GPU whose power was off just before (read from its files on 2026-12-31) Or may the GPU's power be asked off first? Or neither? | None that is firm: the first has Linux's order but not its state, the second is nearer to Linux but sends a request our board has never had (design.md, point 22). The first is the smaller step. Until you answer, neither: the kernel does not send the strap, and the GPU stays at 306 MHz with four units |
| 23 | V2 measured 13.29 W and 2.63 A at most in the minute of steady launches, with no rate raised by us; the target stages' limits are 12 W and 2.4 A, set from Linux's reading. Keep them, or raise these two? | Raise them once, to 16 W and 3.2 A, for T1 to T5 only; the stop at 25 W, 4.8 A or 85 °C and all else stay. Then boot B of V2 runs again. Until you answer, no stage that raises a rate runs (design.md, point 23) |

## Impact

- **Code, when implemented:** `arch/nvidia/src/tegra234` (launch, finish, submits, timers), `arch/nvidia/gpu-kernels` (new kernels), `onnx-rt/src/model_loader` and `onnx-rt/src/ops` (operators, cache, boundary), `arch/aarch64` (reports, stage file, cores), `kernel/src/tegra234/bpmp.rs` and `gpu.rs` (the reading messages, the memory request, the limit of the GPC rate), a small reader for the module's power sensor and its I2C controller, the strap message for the GPU's units, the GPU start with two units, the CPU's rate register, the limits and the fall back, QEMU's stand-in for the power controller in `arch/aarch64/src/thermal_probe.rs`, `docs/benchmarks`.
- **`orin-ga10b-compute-v1`:** loses tasks 10.1, 10.1a and 10.2 to this change. Five of its requirements are touched; design decision 12 lists them, and each is reworded in that change by its own update. In "Load stays within the power supply" the supply's figure changes, and for rates up to the target, and then up to the 25W mode's, the measurement asked for is Linux's reading in that mode together with the module's sensor on the bare board; 35 W, the meter above the 25W mode's rates and one CPU core while the GPU works stay. Its limit of 408 MHz for the GPC clock becomes 612 MHz with two GPU units and stays 408 MHz with four. Its `sources.md` gets the rows for the new messages and rates. Two GPU units are switched off by a message to the power controller and not by the GPU's PMU, so its rule of two PMU commands is not touched; its GPU start, which refuses any count but four today, must accept two.
- **`orin-baremetal-llm-cpu-v1`:** keeps tasks 5.3 and 5.4 (cores). Its rule that the other cores only compute stands. This change adds that the board run waits for the module's sensor up to four cores, and above four for a reading under Linux with eight busy cores (F0) and for F1.
- **`llm-operator-contract-v1`:** owns the back-end boundary, the tolerances and quantised weights. S6's kernels are written so that they can stand behind its boundary, with bounds no wider than its tolerances; quantised GPU kernels are not in this change.
- **`llm-host-comparison-v1`:** owns the comparison, the longer question and the serial lines for CPU and memory rate. This change uses them and does not write them a second time. Its counted run of 2026-12-31 is the source of the target. It needs two new settings and eight tasks, listed in design decision 17, by its own update. Its planned run in the 25W mode (its setting A) is this change's F0.
- **Hardware:** many attended board runs, nine of them for the target and six for full performance (design decision 16); one meter, wanted for the whole board's figures and needed only for R5; visits under Linux, reading only, except that the owner switches Linux's power mode for one of them and back. A person who can cut the power is present at each run.
- **Non-goals:** quantised weights, tensor cores, an open assembler, models other than Granite 4.0 350M, Linux, unattended runs, any rate, GPU unit or core above what Linux was measured at on this board in a mode with a power budget, NVIDIA's MAXN and MAXN SUPER rates, anything that changes the board for longer than one boot.
