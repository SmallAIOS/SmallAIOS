# Design

## Context

See proposal.md for the reason. This part holds what was measured, what was read in the code, and what is not known.

**Board and run.** Seeed reComputer J4012, Jetson Orin NX 16 GB, 8 Cortex-A78AE cores, GA10B GPU, SmallAIOS on the bare board, no Linux. IBM Granite 4.0 350M, question of 37 prompt tokens, answer of 7 steps. Run 2 of 2026-12-31, image of `c5e1849`, serial log `2026-12-31-gpu-step10-run2.log` (not in the repository). Record: `docs/benchmarks/granite-orin-ga10b.md`.

**The baseline. Every stage names one of these logged values.**

| Name | Value | Where logged |
|---|---|---|
| B-cpu-prompt | 12.39 tokens/s (2985 ms), one core | run 2, the CPU's answer |
| B-cpu-answer | 6.08 tokens/s (1150 ms), one core | run 2, the CPU's answer |
| B-gpu-prompt | 10.66 tokens/s (3471 ms) | run 2, the timed answer |
| B-gpu-answer | 8.49 tokens/s (824 ms) | run 2, the timed answer |
| B-gpu-answer-low | 8.22 tokens/s | run 1 of 2026-12-30, the timed answer |
| B-pass | 4334 ms for prompt and answer, 44 token passes | run 2, the timed answer |
| B-launches | 7,520 launches for 7,400 products; 244 us each in the mean, 1835 ms in all | run 2 |
| B-beside | 230 us of CPU work beside each launch | run 2 |
| B-stream | 12.86 GB/s of weights read by the kernels | run 2 |
| B-rates | GPC 306 MHz of 918; GPUSYS 918 MHz; memory 665.6 MHz after the answer, 204 MHz after the first token | run 2 |
| B-heat | 35.4 °C at most in the GPU step, fan at full speed | run 2 |
| B-logits | The timed answer's logits have the bits of the second pass's at all 8 positions, and lie at most 0.000082 from the CPU's | run 2 |
| B-case2 | memory at 2133 MHz by the power controller's own choice; 24.83 GB/s; 28370 us in kernels for a token's 184 launches; 38.5 °C at most; 48 s | case 2 of step 9, 2026-12-30 |

**The owner's decision of 2026-12-31: "I think we want to raise ours to match what we did on linux with llama".** The comparison with llama.cpp on the board's own Linux is to be as near like for like as it can be, with CPU and GPU at the same rates on both sides. Until now this plan held every rate back until a meter was there, and the comparison plan only went the other way and held Linux down to our rates (its setting B). This plan now raises SmallAIOS to the rates that Linux ran at, and to nothing above them. "The target" below means these rates.

**What Linux ran at. Measured on the same board, 2026-12-31,** L4T 36.4.7 in its 15W mode (Linux's default mode on this module: NVIDIA's guide says so, and so does `DEFAULT=2` in the file), llama.cpp b8708, Granite 350M BF16, the whole model on the GPU, 5 counted runs. From the result file of the counted run and the system files that `check` of `llm-host-comparison-v1` recorded, among them a copy of `/etc/nvpmodel.conf`. This Linux is NVIDIA's 5.15 kernel with NVIDIA's own modules. The mainline files cited below (v6.12) describe the same messages and registers; nobody compared them line by line with what the board ran.

| Name | Value | Where from |
|---|---|---|
| L-gpu | 612 MHz under load in every look of the counted runs, 306 MHz idle, 408 MHz in one look just after the load. 612 MHz is the mode's maximum. This is the one GPU rate that Linux shows. Its driver is written to run the GPU's two clocks, GPC0 and GPUSYS, at the same rate (sources table); the two were not read apart | looks of the result file; `nvpmodel.conf`, mode 15W |
| L-units | **Two of the four TPCs were on.** `tpc_pg_mask` was 252: 0xC for the one GPC this module has, which is TPCs 2 and 3 off, and 0xF for the GPC it lacks. `fbp_pg_mask` is 2 in every mode of the file; what the GPU showed for it was not recorded | the mask file; `nvpmodel.conf`; `units_in_use` 2 in the result file |
| L-memory | 2133 MHz in every look, idle and under load. The mode sets no limit for it | looks; `nvpmodel.conf` |
| L-cpu | 1420.8 MHz in every look of the counted runs (1113.6 MHz once in the warm-up). That is the mode's maximum; its minimum is 729.6 MHz | looks; `nvpmodel.conf` |
| L-cores | Cores 0 to 3 online, 4 to 7 off | `cpu/online`; `nvpmodel.conf` |
| L-power | At most 8.04 W, 1.59 A at 5.05 to 5.06 V, at the module's own input sensor (`VDD_IN`). 1.0 A idle. Every reading is a whole multiple of 8 mA and of 8 mV, which is that sensor's step with its 5 milliohm shunt | looks, 2 or 3 in each run, about 0.3 s apart |
| L-heat | 49.7 °C at most; no throttle seen in any run; the three over-current counters read 0. The fan's speed under Linux was not recorded | looks; the counter files in both recordings |
| L-speed | Answer 17.77 tokens/s, prompt 710 tokens/s (medians of the 5 counted runs, the engine's own timing) | result file |

The bare board on the same day (B-rates): GPC0 306 MHz with all four TPCs and GPUSYS at 918 MHz, memory 204 to 665.6 MHz, one core at a rate nobody recorded, power not measured, 37.8 °C at most.

**Where the 4334 ms go.** Three values are measured: the whole (4334 ms), the time in launches (1835 ms) and the mean time beside a launch (230 us). In the code (`answer_run.rs`, `vector_run.rs`) the time "in a launch" runs from the doorbell until the CPU has seen the mark; "beside" is the rest of the call: preparing, the three flushes, dropping the CPU's copies, reading the results, the look beside them. The split of the 1835 ms into rows 2 and 3 is inferred, and row 4 is what is left of the whole.

| Part | ms | Share | Basis |
|---|---|---|---|
| CPU work beside the launches | 1730 | 40 % | 7,520 x 230 us, measured |
| Kernels reading weights | about 1320 | 30 % | 1835 ms less row 3; inferred |
| Fixed cost of a launch between doorbell and mark | about 515 | 12 % | 65 to 70 us each: the line through run 2's times for 1024 and 4096 rows at 204 MHz (448 and 1597 us) meets zero rows at about 65 us. The smallest shape (270 us for 256 rows) lies above that line, so the figure is weak; inferred |
| The CPU's operators, the choice of the token, serial | 769 | 18 % | what is left, about 17.5 ms for each token; not measured apart |

**Corrections to the request that started this change**

| It said | The repository says |
|---|---|
| f32 weights, 704,643,072 bytes | BF16. The bytes are the panel copy of 352 million weights of 2 bytes. The model is in memory twice: the file and the copy |
| Kernels compiled with nvcc | Written in Rust. The pinned compiler makes PTX, `ptxas` makes the image. `nvcc` is only the fallback |
| The answer took 4334 ms | That is the whole timed pass, prompt and answer. The answer's 7 steps took 824 ms |
| Supply 19 V 2.34 A (in the benchmark record) | The owner states 19 V 3.43 A, 65 W, on 2026-12-31 and trusts that figure. It is a rating, not a measurement of what the board draws |

**Two readings of the code disagreed** on how the three flushes after a launch are waited for. Checked for this plan and again in its review: `finish.rs` calls `flush` three times; `flush` (`first_context.rs`) waits through `until` (`copy_ask.rs`) and `wait` (`channel_run.rs`), which pauses `MARK_ROUND_US` = 100 us between looks. So a flush that is still busy at the first look costs 100 us. Whether one is ever busy at the first look is not known.

**Rules that stand.** From `orin-ga10b-compute-v1` (design decisions 15 and 24): at most 35 W planned at the supply; above 32 W measured, no further stage; no GPC clock above 408 MHz and no memory rate above UEFI's without a power measurement of the same load; one rate per run, and load begins with a short burst; never 1173 MHz; one CPU core while the GPU works; a person at the power for each run; the page tables are the only fence around the GPU. From `llm-host-comparison-v1` (design decision 7): the module's own input takes at most 5 A, about 25 W on a carrier that feeds it 5 V. From the owner: nothing irreversible on the only board, and "we definitely don't want to destroy the chip". The decision of 2026-12-31 changes one of these rules, for the target and for nothing above it: decision 14 says which, and why.

**That change's power figures are calculated, not measured:** 24 W for Granite at 306 and 204 MHz, 33 W with the memory at 3199 MHz, 33 to 38 W with the GPU at up to 918 MHz as well. They come from another board's figures. P0 replaces them.

## Hardware claims and their sources

Looked up again on 2026-12-31. None of it was measured on our board.

| Claim | Source | What it does not say |
|---|---|---|
| The Orin NX module takes at most 5 A at its input. Under Linux its firmware slows CPU and GPU at 25 W on average and at 30 W for a moment | [NVIDIA forum, staff answer](https://forums.developer.nvidia.com/t/vdd-in-voltage-issue-about-orin-nx-16g-with-super-mode/321245); [Jetson Linux guide r36.4, power and performance](https://docs.nvidia.com/jetson/archives/r36.4/DeveloperGuide/SD/PlatformPowerAndPerformance/JetsonOrinNanoSeriesJetsonOrinNxSeriesAndJetsonAgxOrinSeries.html) | Whether that slowing is active without Linux. We do not count on it |
| NVIDIA's 25 W mode for the Orin NX 16 GB: 8 cores at up to 1497.6 MHz, 4 TPC, GPU at up to 408 MHz, memory at up to 3199 or 3200 MHz. Its MAXN mode has no power budget: 1984 MHz, GPU 918 MHz | the same guide | The power of our load. Our CPU rate under UEFI is not known |
| Seeed tells owners of a J4011 or J4012 not to use MAXN SUPER (40 W, GPU 1173 MHz): the carrier's cooling is not enough and the module may be damaged for good | [Seeed wiki, J401 flash page](https://wiki.seeedstudio.com/reComputer_J4012_Flash_Jetpack/) | Anything about standard MAXN |
| The memory rates that can be held on an Orin NX are 204, 665.6, 2133 and 3199 MHz; another request is rounded up without an error. Under Linux a held rate is overridden by the bandwidth manager unless that is halted, and the read-back still shows the rate asked for | [arXiv 2606.16106](https://arxiv.org/html/2606.16106v2), Orin NX 16 GB, L4T 36.4.3 | How our 21-byte message behaves. That paper uses the power controller's debug interface |
| With the memory at 2133 instead of 3199 MHz, a made-up product limited by memory took 44.5 % longer on an Orin NX; decoding with a 1.5B model 18.7 % longer. The made-up product read about 81 GB/s | the same paper, under Linux with ONNX Runtime and llama.cpp | Our kernels' rate. We logged 24.83 GB/s at 2133 MHz |
| One report of an AGX Orin whose power controller stopped in memory training during restarts; the reporter asks whether a limit of 2133 MHz avoids it | [NVIDIA forum](https://forums.developer.nvidia.com/t/jp-7-2-1-hangs-jetson-agx-orin-during-a-reboot-stress-test/385171) | That a rate request caused it. Another board, another release |
| A warp shuffle passes a value between the 32 threads of a warp without shared memory | [CUDA guide text, "Warp Shuffle Functions"](https://cloud.tencent.com/developer/article/1173233) (a copy of NVIDIA's text; NVIDIA's own page was not reached) | Anything across warps. Whether GA10B runs it under our bare launch |
| The 15W mode of the Orin NX 16 GB: 4 cores at up to 1420.8 MHz, 2 TPC, GPU at up to 612 MHz. It is the default mode. The 25W mode has four TPCs and at most 408 MHz; only MAXN, which has no power budget, has four TPCs at more. So none of NVIDIA's budgeted modes runs four TPCs at 612 MHz | the same guide, and the copy of `/etc/nvpmodel.conf` from our board (measured there: `CPU_A78_0 MAX_FREQ 1420800`, `GPU MAX_FREQ 612000000`, `TPC_PG_MASK 252`, cores 4 to 7 off, `EMC MAX_FREQ -1`, `DEFAULT=2`; 25W: `TPC_PG_MASK 240`, `GPU MAX_FREQ 408000000`) | The guide's table gives 3200 MHz for the memory in this mode; our board showed 2133 MHz |
| The power controller (BPMP) has the SoC's core rails under its direct control: VDD_CORE, VDD_CPU, VDD_GPU, VDD_CV; they are set up from its own device tree. It also writes most clock registers. For the CPU: "Hardware, with the assistance of the BPMP firmware, ensures that the CPU voltage is appropriate" for the rate asked for | the same guide | Which rail moves by how much at which rate. That it is the same without Linux: nothing in the guide ties it to Linux, but on the bare board we have only seen our own GPC request for 306 MHz accepted and read back |
| Heat limits of the Orin NX: Linux slows down at 99.0 °C and switches off at 104.5 °C; the power controller slows down at 103.0 °C and cuts off at 105.0 °C | the same guide; `orin-thermal-fan-v1` read the 105.0 °C cut-off from the power controller on our board | That the cut-off works under our kernel: it was never tried |
| Limits at the module's input, set for `VDD_IN`: 25 W on average (alarm OC2, CPU and GPU slowed to 50 %), 30 W for a moment (OC3, 87.5 %), under-voltage at about 4.5 V (OC1). The slowing is done in hardware, and the power controller's firmware handles the alarms. Under Linux the two current limits can be changed through the sensor's files | the same guide | Who writes the limits when Linux is absent. If they sit in the sensor's own limit registers (inferred from the last sentence), they may be unset on the bare board: those registers start at full scale, which never alarms (TI's data sheet). T0 asks the power controller, T1 reads the sensor's two limit registers. We count on no alarm |
| The module has a 3-channel INA3221 power sensor at I2C address 0x40: channel 1 `VDD_IN` (the whole module), 2 `VDD_CPU_GPU_CV`, 3 `VDD_SOC`; each with a 5 milliohm shunt, on the I2C controller at 0x0c240000 (clock 49, parent 102, and a reset of its own) | the same guide; Linux v6.12 `tegra234-p3767.dtsi` lines 86 to 112, `tegra234.dtsi` lines 3852 to 3869, `tegra234-clock.h` lines 111 and 205 | Whether that controller's clock and pins are ready after UEFI. Whether any firmware uses the controller while our kernel runs (assumed not: Linux drives it as an ordinary controller of its own) |
| INA3221: shunt voltage of channel 1 in register 1, bus voltage in register 2 (channels 2 and 3 in registers 3 to 6); one step is 40 uV and 8 mV, the value sits above the lowest 3 bits; register 0 is the configuration and starts as 0x7127: all three channels, measured without pause, one sample of 1.1 ms each, no averaging. Registers 7 and 8 are channel 1's two alarm limits and start as 0x7FF8, full scale. **Reading register 0x0F clears the alarm flags**, so a reader that must change nothing never reads it | Linux v6.12 `drivers/hwmon/ina3221.c` lines 22 to 58, 225 to 245 and 311 to 314; [TI's data sheet](https://www.ti.com/lit/ds/symlink/ina3221.pdf), register map and sections 8.2.1 to 8.2.9 and the mask/enable register, read on 2026-12-31 | How the boot firmware left the configuration and the limits on our board |
| Clock messages: get rate 1, set rate 2, round rate 3, is enabled 6, enable 7, "all info" 14 (with a flag "rate change denied"), "highest rate at the lowest voltage" 16 | Linux v6.12 `bpmp-abi.h` lines 1099 to 1136, 1293 to 1299 | What our firmware answers to 14 and 16 |
| Memory: message 31 returns the table of memory rates with the time each change takes, at most 14 rows. Message 83 ("bandwidth manager") has three commands: ask whether a command exists (1); "calculate and set" (2) with a client number, two bandwidths, and a floor in kB/s or kHz, 21 bytes with the command; set a highest rate (3). The memory clock is number 31 | `bpmp-abi.h` lines 324, 342, 2092 to 2101, 2320 to 2413; `tegra234-clock.h` line 80 | Which client number a kernel like ours may use. Whether our firmware knows command 3 |
| Under Linux the memory rate follows requests of message 83, "calculate and set", one for each client (the CPU's clusters, the GPU and others), with the floor given in kB/s. NVIDIA's GPU driver asks for a floor that grows with the GPU's rate: at its start for the highest GPU rate, again at each change of rate, and none when it switches the GPU's clocks off. Mainline Linux never sends command 3, "set a highest rate". For clock 31 it records the table's lowest and highest rate as the clock's range, and root can narrow that range through debug files. The power controller also raises the rate by itself above 30 % use and lowers it below 20 % | Linux v6.12 `drivers/memory/tegra/tegra234.c` lines 1038 to 1097 (the file has no use of command 3), `tegra186-emc.c` lines 97 to 214; NVIDIA's open GPU driver, `os/linux/platform_ga10b_tegra.c` lines 77 to 97, 393 to 398, 510 to 516 and 582 to 604 (OE4T's mirror of `linux-nvgpu`, branch `l4t/l4t-r36.4`); the guide | What a narrowed range sends to the power controller: that is in Linux's clock framework, which we did not read. Which client number a kernel like ours may use. How a floor in kB/s becomes a rate. Nobody we read sends a floor in kHz, although the message allows it |
| CPU rate: a number N of 9 bits in one register for each core, at 0x0e000000 + 0x2000 + 8 x core. Linux writes the same N to the register of every online core of a cluster. The rate is the reference rate x N / (two dividers). Message 67 returns reference rate, dividers and the lowest and highest N of a cluster. Linux uses only the lowest N plus whole steps, and the highest N; a step is the input divider times the number of reference periods in 50 MHz, rounded up, chosen to match the firmware's voltage table. Linux's driver writes that register and calls no voltage regulator | Linux v6.12 `drivers/cpufreq/tegra194-cpufreq.c` lines 22 to 32, 124 to 140, 237 to 241, 646 to 651 (the file has no regulator call); `bpmp-abi.h` line 327 and the two structures of message 67 (lines 2659 to 2676); `tegra234.dtsi` line 4004; the guide's sentence on the CPU's voltage, two rows up | Our board's reference rate and dividers. Linux's rates on it (729.6, 1113.6, 1190.4, 1420.8, 1497.6, 1984 MHz, from `nvpmodel.conf` and the looks) are all whole multiples of 12.8 MHz and not all of 38.4 MHz, so N for 1420.8 MHz is more likely 111 than 37 (calculated, not read). What writing one core's register does when Linux would write all of a cluster's |
| CPU rate, read: a register for each core at 0x0e000000 + 0x30000 + 0x10000 x cluster + 0x9000 + 8 x core holds two counters, one at a fixed 408 MHz and one at the core's clock | the same file, lines 34 to 37, 143 to 160, 193 | |
| Message 84 returns, for each over-current alarm, whether its slowing is switched on and how often it fired. Thermal command 4 returns a zone's cut-off temperature | `bpmp-abi.h` lines 343, 1742 to 1753, 1905 to 1934 | What our firmware answers |
| GPU units. On the real chip NVIDIA's driver does not switch TPCs off itself: its two routines for it are empty for GA10B, with the note that the power controller does it. The driver sends the masks to the power controller with message 68, "set a strap" (command 1): id 1 for the GPCs, id 2 for the FBPs, id 3 for the TPCs of GPC 0. A strap is read by a unit when it starts and holds "until the unit is restarted". The masks in force can be read in the GPU at 0x820c38 (TPCs of GPC 0) and 0x820d38 (FBPs) | NVIDIA's open driver (OE4T's mirror, branch `l4t/l4t-r36.4`): `hal/init/hal_ga10b.c` lines 1803 to 1816, `os/linux/platform_ga10b_tegra.c` lines 57 to 63 and 346 to 460, `include/nvgpu/hw/ga10b/hw_fuse_ga10b.h` lines 63 to 76; Linux v6.12 `bpmp-abi.h` lines 328 and 2910 to 2949 | Whether our firmware takes the message from our kernel: the driver itself expects that the answer may be "not known" or "not permitted". At which moment the power controller applies the mask. NVIDIA's names for these registers carry the word "fuse"; nothing we read says that the message burns one, and every GPU start on the bare board has shown four TPCs (our driver refuses any other count), also on the days after Linux had run with two (measured), so Linux's setting did not outlast the restart |
| The TPC mask "can be set once before the GPU golden context is created"; another mask needs a restart of Linux | the guide | |
| NVIDIA's driver is written to "run gpc0, gpc1 and sysclk at same rate" | the same driver, `os/linux/platform_ga10b_tegra.c` lines 64 to 70 | What GPUSYS (clock 304) was in the counted runs: not read. On the bare board it is 918 MHz while GPC0 is 306 MHz |
| Model sizes: Granite 4.0 1B 3.26 GB and Micro (3B) 6.81 GB in BF16; gpt-oss-20b 13.76 GB | `orin-baremetal-llm-cpu-v1`, design.md | |
| 4-bit weights take about 4.5 bits each with their scales | `llm-operator-contract-v1`, design decision D6 | |

## Goals / Non-Goals

**Goals:**
- An order of stages by gain for each risk, each one small enough for one review and one board visit.
- A figure for each stage that a later reader can check against a named line of a log.
- Speed figures that `llm-host-comparison-v1` can set beside llama.cpp and vLLM without recalculating.
- A base for larger models: fewer submits, results that stay on the GPU, a prompt taken in pieces.
- SmallAIOS at the rates that Linux ran at on this board, reached without risk to the chip, so that the comparison can be made at equal clocks.

**Non-Goals:**
- A promise of any speed. Expected values are calculations until a board has logged them.
- Quantised weights, tensor cores, other models, the open assembler.
- Any change that outlasts a power cut.
- Any rate above what Linux ran at, without a meter.
- Cores and GPU working together. The rule of one core stays.

## The stages

"Bits equal" means equal to the CPU stand-in that adds in the kernel's order, with the kernel's fused multiply-adds, as in step 10. "Reference tokens" are 791, 6864, 315, 9822, 374, 12366, 13 and the end. "Second pass" is the pass of step 10 in which the CPU compares every result of the GPU. It always includes that step's other rule: the logits of the timed answer have the bits of the second pass's at every position (B-logits). Nobody compares the timed answer's own products, so this is the only check on them, and no stage may drop it.

Every expected value below is a calculation from logged values, marked as such, or the word unknown. None is a promise.

### Speed stages: clocks as the board chooses them today, and no new hardware

| Stage | What | Starts from | Expected, and its basis | Check of the answer | Needs |
|---|---|---|---|---|---|
| S0 | Timers and rates on serial. No change of behaviour | Nothing is known about the split of B-beside or of the 17.5 ms | No gain. The parts of a launch add up to its "beside" figure within 5 % (our margin). Answer rate not below B-gpu-answer-low, 8.22 | Reference tokens; second pass as in step 10 | One visit |
| S1 | Less CPU work beside each launch | B-beside, 230 us; 1730 ms of B-pass | Unknown until S0. The goal is 100 us, as `orin-ga10b-compute-v1` set it before step 10 (design decision 26); nothing measured says it can be reached. If it is: 978 ms less, prompt about 13.9 and answer about 10.7 tokens/s (calculated: 130 us less for each of 6,232 and 1,288 launches) | Bits equal in the second pass. The table of what is judged changes: decision 3 | S0; a review; one visit |
| S2 | Several launches in one submit where they share an input | 184 submits for a step, 168 for a prompt token (B-launches) | 113 and 112 submits (counted: three products become one in each of 28 layers, the head's 16 become one). Gain in ms unknown until S0 gives the cost of a wait and its flushes | Bits equal in the second pass | S0; new command order in the simulator; one visit |
| S3 | A kernel that takes up to 8 prompt vectors in one pass (was task 10.1a) | B-gpu-prompt, 10.66; 6,232 launches for the prompt | 856 launches (counted: 5 pieces of 168, and the head's 16). About 27 to 35 tokens/s, calculated: 856 launches at today's 230 and 68 us, the weights read 5 times and not 37, the kernel's time for a piece taken as 1 to 3 times that for one vector, and 17.5 ms on the CPU for each token. None of these parts is measured apart, and the last is the largest. Unknown: whether the kernel is still limited by memory with 8 times the arithmetic for each byte | Bits equal for each vector, if each keeps its sums and their order. Prompt rate above B-cpu-prompt of the same boot, or the stage is recorded as no gain | S0; new kernel; PC's GPU; one visit |
| S4 | The CPU's operators: cache appended in place, no conversion to bytes and back, less bookkeeping | About 17.5 ms for each token (remainder, not measured) | Unknown, measure first with S0's sums for each kind of operator | Bits equal to the code before, logits included, since no sum changes its order | PC only; measured at the next visit |
| S5 | More CPU cores for the CPU-alone answer (tasks 5.3, 5.4 of `orin-baremetal-llm-cpu-v1`) | B-cpu-prompt 12.39, B-cpu-answer 6.08 | Answer between about 8 and 14 tokens/s with 7 workers, calculated: one core reads the 0.70 GB of a step in about 147 ms (164 ms less the 17.5 ms above; inferred), 4.8 GB/s. More cores cannot read faster than the memory gives: 12.86 GB/s were logged at 665.6 MHz (B-stream), and at 204 MHz about 6.5 GB/s are possible by calculation. The memory's rate in the CPU's answer was never logged. Prompt: unknown until S0 gives the operators' share | Bits equal: only whole rows are shared out, each row is summed on one core in the same order | QEMU first. On the board up to 4 cores, which is L-cores, after T1 and T3, one core more for each attended run, the module's sensor read at each. Cores 5 to 8 after P0, with the meter; decision 8 |
| S6a | Residual add and RMS norm on the GPU, results stay there | The CPU's 769 ms of B-pass, about 18 % | Unknown for each part alone; S0 gives each kind's share | Add: bits equal. Norm: stated bound for each result (other order of the sum, rsqrt). Reference tokens, logit distance printed | Reductions on the GPU: decision 6 |
| S6b | The MLP's activation on the GPU | as S6a | as S6a | Stated bound (exp), reference tokens | S6a |
| S6c | Rotary positions, attention and the key/value cache on the GPU | as S6a | as S6a | Stated bound, reference tokens; the cache on the GPU compared with the CPU's in the second pass | S6b |
| S6d | Embedding, head and the choice of the token on the GPU | 100,352 logits read back for each token today | Unknown | The chosen token equals the CPU's choice from the same logits; logits read back in the second pass | S6c |
| S6e | One submit for a token | 113 submits for a step after S2 | Unknown. The GPU's time for the moved operators was never measured, so no figure for the whole is given. A lower bound, not a forecast: the kernels' reading alone is about 1320 ms of B-pass today, and about 360 ms if S3 reads the weights 12 times and not 44 (inferred) | Reference tokens; second pass compares every kernel's result | S6d |

In every S6 part the second pass works as in step 10: the CPU computes each kernel's result from the inputs that the GPU had, read back, and its results are only compared with, never used. So a bound is for one kernel and does not have to cover what earlier kernels added.

### Target stages: up to the rates Linux ran at, one clock at a time, attended

New with the decision of 2026-12-31. They need no meter: decision 14 says what stands in for it. They do not wait for S1 to S6 and do not change them; T0 can share S0's visit. Each ends by itself and leaves nothing behind after a power cut.

| Stage | What | Starts from | Target, and its basis | Limit | Way back |
|---|---|---|---|---|---|
| T0 | Read and print. No request that changes anything | The rates of B-rates; the CPU's rate, the tables and the firmware's limits unknown | No gain. The list of decision 13, "read first" | Nothing can be exceeded | Nothing changes |
| T1 | Read the module's own sensor on the bare board: `VDD_IN` voltage and current, idle, in the CPU's answer, in the GPU's answer and in 60 s of case 2, at today's rates. Also, once, its configuration and channel 1's two limit registers | Nothing measured on the bare board. L-power under Linux: 1.0 A idle, 1.59 A at most | A figure for each; no gain. It is the first power figure of our own load | The limits of decision 15 apply from here on | Nothing is written to the sensor. To reach it the kernel switches on the I2C controller's clock, releases its reset and sets the controller up; all of that is gone after a power cut. No pin setting is changed: if the pins are not set, the stage stops and says so |
| T2 | Hold the memory at 2133 MHz with a floor (was R1, and task 10.1 of `orin-ga10b-compute-v1`). No request names a higher rate | 204 to 665.6 MHz and B-stream, 12.86 GB/s | L-memory. Reading rate about 1.9 times B-stream, as in B-case2, where the power controller chose this rate by itself on the bare board. Tokens/s unknown | Decision 15 | The floor is taken back; then a power cut |
| T3 | The working core at 1420.8 MHz; later each further core as S5 starts it | Unknown until T0. If the boot firmware leaves a higher rate, this stage lowers it | L-cpu. Gain or loss unknown until T0 | Decision 15. Only the one number N that gives 1420.8 MHz, and only if it lies within the firmware's own lowest and highest and on a step that Linux would use | The N read at T0 is written back; then a power cut |
| T4 | The GPU with two TPCs, as Linux had (owner decision 9), in three parts, each its own visit: started with two TPCs at 306 MHz, no clock raised; then the GPC clock at 408 MHz; then at 612 MHz. A rate is asked for only if the power controller's rounding gives exactly that rate | 306 MHz with four TPCs (B-rates) | L-gpu and L-units. Unknown, measure first: case 2 at each part | Decision 15, at every part. Never above 612 MHz. With four TPCs never above 306 MHz | 306 MHz is asked for again; then a power cut, after which the GPU shows four TPCs again |
| T5 | All three at the target in one boot, the recorded question, 3 boots; then the CPU-alone answer on up to 4 cores (S5) | T2, T3 and T4 each passed alone | The figures for the comparison's new setting (decision 17) | Decision 15 | As T2 to T4 |

### Power measurement, then rate stages above the target: separate, attended, later, with a meter

Nothing here is needed for the target. R1, R2 and R4 of the first plan are now T2 and steps of T4; their names are not used again.

| Stage | What | Starts from | Expected, and its basis | Limit | Way back |
|---|---|---|---|---|---|
| P0 | Measure the power of the present load with a meter at the 19 V side: idle, the CPU's answer, the GPU's answer, 60 s of case 2, each beside T1's reading of the module's sensor | T1's readings, which leave out carrier, fan and stick | A figure for each; no gain. The difference to T1 is the share that is not the module's | The ceiling of decision 9. Above it: stop, and no R stage | Nothing changes |
| R3 | Memory at 3199 MHz | 2133 MHz of T2 | Unknown on our board. One paper measured 44.5 % more time at 2133 than at 3199 MHz for a made-up product limited by memory, on an Orin NX under Linux (sources table) | Ceiling of decision 9, read in a burst of at most 10 s first; 85 °C. Calculated in `orin-ga10b-compute-v1`: 33 W, which is above its 32 W rule; the reading decides. Above what Linux ran at: only by a new owner decision | The rate before is asked for again; then a power cut, after which a cold start shows the rates of B-rates. The power controller must still answer after the stage |
| R5 | GPC clock 918 MHz, or four TPCs at more than 306 MHz | 612 MHz of T4 | Unknown, measure first | as R3. Calculated at 33 to 38 W; if the reading before it leaves no room, it is not run | as R3 |

An R stage is run only if P0 and the stage before it have a recorded power figure, and only if that figure leaves room below the ceiling for the stage's allowance. The allowance is the whole increase that `orin-ga10b-compute-v1` calculates for its kind (9 W for the memory from 204 to 3199 MHz, 5 W for the GPU up to 918 MHz), until readings of our own replace it. After a reading above 32 W there is no further stage, as `orin-ga10b-compute-v1` rules. The burst is how "the power of the same load is measured first" is met with a meter: 10 s at most, the person reading, the hand on the power.

## Decisions

### 1. Measure before thinning
S0 lands alone and changes nothing else. Without it S1 and S2 would be judged by guesses: the split of the 230 us is unknown, and so is the fixed cost of a launch.

S0 prints, for the timed answer and for the second pass:
- for each launch part, the sum of microseconds: preparing, waiting for the mark, each of the three flushes, reading results back, looking beside them, looks after the PMU and error registers;
- how many flushes were busy at the first look;
- for each kind of CPU operator, the sum of ticks around it;
- the mean time of a launch for each of the five shapes;
- the CPU core's rate, from a loop of dependent additions against the counter;
- the memory's rate at each answer, on the CPU path as well.

The last two are also planned in `llm-host-comparison-v1`. Whichever change lands first writes them; the other uses them.

*Alternative:* thin first and compare whole-pass times. Rejected: one figure cannot say which removed check paid.

### 2. Speed is counted as the comparison counts it
Prompt rate is prompt tokens divided by the time until the first answer token is known. Answer rate is the answer tokens after the first, the end included, divided by the time between first and last. These are the definitions of `llm-host-comparison-v1`, and B-gpu-prompt and B-gpu-answer already follow them. Each stage's figure is the median of at least 3 boots, with lowest and highest. Seven steps are few; once that change's longer question exists, each stage runs it as well, and the 7-step figure is called provisional.

Each result carries GPC, memory and CPU rates, the number of cores, the highest temperature, and the power: from T1 on the module's input as its own sensor reads it, from P0 on the meter's reading as well, each named by where it was read. A value not measured is written as "not measured".

### 3. What S1 may remove, and what it may not
May change, since the same bytes reach the same places: fills in bulk instead of word by word; the vector written at its own length; one cache clean of a place where three are made today; one look at the error registers for each launch; the flush wait with 5 us pauses.

May run less often in the timed answer, by owner decision 6: the comparison of the guard bands, and the second reader's walk over the entries of the ring that this launch did not change, once for each token.

Stays for every launch: the second reader's comparison of everything that is new for this launch (descriptor, constants, commands, its entry of the ring) before the doorbell, because that is what keeps the GPU from an address of ours that nobody checked; the sign in each result row that says "nobody wrote here"; the wait for the mark by one aligned read; all cache maintenance that step 6 showed is needed; the look after the PMU within 100 ms. The second pass keeps every check it has, and the logits of the timed answer are still compared with its own, bit for bit.

Whether the three flushes are needed at all after a launch that already writes the shader caches back is not known. It is tried the way step 6 tried cleaning: a run with them and a run without, both compared in a second pass. Until then they stay.

*Alternative:* drop the guards in the timed answer altogether. Rejected: the page tables are the only fence, and a stray write would then be found a whole answer later.

### 4. Several launches in a submit only where inputs are independent
q, k and v of a layer read the same vector. The 16 pieces of the head read the same vector. These go into one list of commands with one wait at its end. Products whose input is another's result stay apart until S6. New on the board: more than one start before a wait for idle. So the simulator must refuse a list that the plan does not name, and the first run on the board is a second pass, in which every result is compared.

### 5. The prompt goes in pieces, as the CPU already takes it
The boundary between runtime and GPU already carries several vectors; they are split into single launches behind it. S3 puts a kernel there that reads each weight once for up to 8 vectors and keeps, for each vector, the sums and their order of `mv_panel`. So the stand-in on the CPU is the present one, called once for each vector. Eight is the starting size; the PC's GPU and then the board say whether 4 or 16 is better.

Tensor cores are not used: as far as we know they take both inputs in a 16-bit or shortened form, so the f32 vector would be rounded and the bits would no longer be the CPU's. Not looked up further, since they are not planned.

### 6. Reductions on the GPU need a way to add across threads
Norm and attention add over a row. The bare launch refuses kernels with shared memory, because two descriptor fields have no source yet. Two ways:

- a warp shuffle, which needs no shared memory and reaches the 32 threads of one warp (sources table), with a result for each warp that a second small kernel adds up;
- find the source for the two fields and allow shared memory.

The first is taken, since it adds nothing to what the GPU may reach. Its order of sums is new, so each such kernel gets its own stand-in on the CPU and a bound proven for that order. Not known: whether GA10B runs the shuffle under our bare launch. The PC's GPU cannot say; the first compared pass on the board does, and an "instruction that it does not know" in the error words ends it.

### 7. A kernel that cannot keep the CPU's order gets a bound before it runs
For norm, activation and attention the order of a sum or the GPU's exp and rsqrt differ from the CPU's. A claim of equal bits would be false there. For each such kernel the bound is derived and committed before its first board run, and it is no wider than the tolerance that `llm-operator-contract-v1` sets for that kernel (its decision D7: 1e-4 + 1e-4 of the value, twice that for attention), so that the kernel can later stand behind that change's boundary. A result is judged against it in the second pass. The residual add changes no order and keeps equal bits. Beside it: the tokens must equal the reference, and the largest logit distance from the CPU's answer is printed, as today. The logged distances of run 2, at most 0.000082, are the value a new stage is set beside; a stage whose distance is more than 10 times that needs a written reason before it counts (our margin).

### 8. Cores: workers compute rows and nothing else
The work stays in `orin-baremetal-llm-cpu-v1`, whose design already says that the other cores only compute: no heap, no console, no hardware. This change adds what the reading of the code found, and a condition:

- The allocator has no lock, which is why that rule must hold without exception. Workers write into their part of the output in place.
- A second core most likely starts at EL2 and needs the same way down to EL1 as the first. Not checked on this board.
- Cores are used for the CPU-alone answer only. With the GPU working, one core works, as the standing rule says.
- **More cores draw more power, and nobody has measured how much on the bare board.** Under Linux four cores were online at 1420.8 MHz while the module drew 8.04 W at most (L-cores, L-power), but llama.cpp kept the model on the GPU, so that says little about four busy cores. Here the board run of S5 comes after T1 and T3: up to four cores, which is what Linux had, one core more for each attended boot, the module's sensor read at each count, the limits of decision 15, the existing temperature gate. Each started core gets the target's N in its own rate register before it computes, as Linux does for every online core. Cores 5 to 8 are above the target: they wait for P0 and the meter, and for the ceiling of decision 9. The way back is the next boot: cores are started in each boot anew.

### 9. Rates are asked for in one boot and are gone at the next
This holds for the target stages and for the R stages alike. A line in a file on the stick names the stage, as the step file does today. Without it no rate is asked for. The request is a message to the power controller, or for the CPU one register write, and is held nowhere that keeps it without power. The first cold start after each rate stage checks this: memory 204 MHz as the board starts, and GPC 306 MHz after our own first request (its preset is 918 MHz with the clock off), as in B-rates.

**The ceiling, for the stages above the target (P0, R3, R5, cores 5 to 8).** The target stages have their own limits at the module's sensor (decision 15) and do not wait for this figure. A meter at the 19 V side reads module, carrier, fan and stick together. Two limits count: the 35 W of `orin-ga10b-compute-v1`, and the module's own input of 5 A, about 25 W at 5 V, which that plan did not know. The owner's supply of 65 W (rated) removes neither. Our meter cannot tell the module's share from the rest. So until the rest's share is measured, the ceiling at the meter is 25 W, as if all of it were the module's. That errs on the safe side. Once the rest is known (under Linux, the meter beside the module's own sensor, fan at full speed; a visit of `llm-host-comparison-v1` can do it), the ceiling is 25 W plus that share, and never above 35 W. This is our proposal; the figure is the owner's (decision 2), and task 14.3 writes it here with its date.

The image offers an R stage only if the repository records a power figure for the stage before it. The run begins with a burst of at most 10 s with the meter read by the person at the board; above the ceiling the power is cut and the stage is recorded as not run. The stage also ends itself at 85 °C, on a refusal by the power controller, and on any wrong token. A refusal is not asked again. At its end the stage asks for the rate before, and the power is then cut, as after every passed GPU step.

Each rate and the message that asks for it enter the code only with a row in `orin-ga10b-compute-v1`'s `sources.md`, as that change rules for every power controller constant.

The power controller moves the memory rate by itself today. Whether our request holds it, and whether it then falls again when the load ends, is not known; T2's first run says. Under Linux a held rate was seen to be overridden while its read-back still showed the rate asked for (sources table). So the rate that counts is the one measured: T2 is called by the rate that the reading rate of case 2 fits, and not by the power controller's answer alone.

The first plan kept even the 408 MHz that the standing rule permits behind the meter (its owner decision 3). The decision of 2026-12-31 replaces that: decisions 13 to 15.

### 10. The GPU is never silently replaced
A failed launch, a late mark, a closed gate or a result outside its bound ends the answer. The CPU does not finish it. `llm-operator-contract-v1` binds each kernel to a back end from an ordered list when a session is made. That is no contradiction as long as it happens before the answer and is told: the list decides once, serial says what it decided, and nothing changes hands afterwards. Beside each answer serial names, for each kind of operator, whether the CPU or the GPU did it, and how many of each. An image that would run a stage on the CPU because the GPU part is missing does not offer the stage.

### 11. What moves from `orin-ga10b-compute-v1`

| Its task | Here |
|---|---|
| 10.1 memory rate message | T2, task group 10 |
| 10.1a several vectors in one pass | S3, task group 4 |
| 10.2 memory rate, GPU rate | T2, T4; above the target R3, R5 |
| 10.2 batched prompt | S3 |
| 10.2 tensor cores | Not planned: decision 5 |

That change's task 8.1 (power plan) stays there and is closed by T1's and P0's figures. Its tasks 7.6 and 11.x stay.

### 12. Requirements of other changes that this one touches

Their specs are not in `openspec/specs/` yet, so this change cannot carry a delta for them. Each is changed in its own change, by its own update, before the stage that needs it runs on the board (tasks 3.4, 4.4 and 12.4).

| Requirement of `tegra234-gpu-compute` | It says | Stage | What is asked |
|---|---|---|---|
| Products that nobody compares have a sign of their own | After the mark of each launch the memory beside the results is as before | S1 | In the timed answer the bands are compared once for each token; owner decision 6 |
| Memory of a launch is used again only when it has ended | The second reader compares the new content and all entries of the ring before the doorbell | S1 | The new content for every launch as today; the unchanged entries once for each token; owner decision 6 |
| A result counts only when it is in memory | A launch is finished when its writes are visible to the CPU | S1, task 3.6 | Unchanged unless the pair of runs shows that the three flushes are not needed; then its wording names what makes the writes visible |
| Launches obey the temperature rules | The gate is asked between launches; no second launch runs at the same time | S2 | The launches of a group run one after another on the one channel. The gate is asked before the group, and a group is planned for at most 1 second |
| Load stays within the power supply | 35 W at a 19 V, 2.34 A supply; one core while the GPU works; above 408 MHz or UEFI's memory rate the power of the same load is measured first, with a meter or with the module's sensors in L4T plus an allowance | T2, T4, P0, R3, R5 | The supply's figure is corrected to the owner's 19 V 3.43 A, rated. The 35 W and the one core stay. The module's 5 A is added. For rates up to the target the measurement is Linux's reading at those rates together with the module's sensor read on the bare board at every step (decision 14); its constant for the highest GPC rate becomes 612 MHz, with a row in `sources.md`, and message 68 gets its rows there. Above the target the meter stays |

`baremetal-llm-generation` (of `orin-baremetal-llm-cpu-v1`) is tightened only: S5 on the board waits for T1 and T3 up to four cores, and for P0 above four.

### 13. The target is what Linux ran at, and nothing above it

| | Linux, 15W mode (measured) | Bare board today | Target |
|---|---|---|---|
| GPU core clock (GPC0) | 612 MHz under load, two of four TPCs | 306 MHz, four TPCs | 612 MHz, never more, and only with two TPCs (owner decision 9) |
| GPUSYS clock | Not read. Linux's driver is written to keep it at GPC0's rate | 918 MHz, as the board starts | Left as the board starts it, until it was read under Linux (owner decision 16) |
| Memory | 2133 MHz throughout | 204 to 665.6 MHz, the power controller's choice; 2133 MHz once, in case 2 | Held at 2133 MHz by a floor. No cap is sent |
| CPU | 1420.8 MHz, the same for all four cores | Not recorded | 1420.8 MHz for each working core, also if that is lower than what the boot firmware leaves |
| Cores | 4 online | 1 | 1 while the GPU works, as the standing rule says; up to 4 for the CPU-alone answer |

A table of the comparison is called "at equal clocks" only if each of our three rates, as seen, lies within 5 % of Linux's (that change's rule). So a stage that ends at a lower step is recorded with the rate it reached and is not called by the target.

**How each rate is set without Linux.** "Source" rows are in the sources table above; "measured" is on our board; "assumed" is our reading and is checked at T0 or at the stage.

| Rate | How | Who moves the voltage | Known, and how | Not known; read from the board first |
|---|---|---|---|---|
| GPU core clock | The clock message "set rate" for clock 41 (GPC0), after "round rate" has said what the request would give. The code on develop sends both already, limited to 408 MHz (`kernel/src/tegra234/gpu.rs`, `GPC_MAX_MHZ`) | The power controller: it has VDD_GPU under its control (source). We send no voltage request and have none | 306 MHz asked for, answered and read back (measured). 612 MHz under Linux on this board (measured) | Which rates between 306 and 612 MHz it offers (round rate for 408, 510, 612). Whether it refuses above some rate without Linux. The answer to "highest rate at the lowest voltage" |
| TPCs in use | One message to the power controller before the GPU's power is switched on: message 68, "set a strap", id 3, value 0xC (TPCs 2 and 3 off), which is what Linux's driver sends for this mode (source). No command to the GPU's PMU and no write of ours to a GPU register. Our driver starts all four today and refuses any other count; its buffers are already laid out for fewer (`falcons.rs`, `context_walk.rs`), but it never ran with fewer | The power controller applies the mask (source). How, we did not read | Two under Linux, four on the bare board at every start (measured). The mask does not outlast a restart (measured, see the sources table) | Whether our firmware knows message 68 and takes it from us. Whether the GPU then shows two TPCs at 0x820c38. Whether our start of the GPU, written and tested for four, works with two: the first run with two is at 306 MHz, with the compared kernels of step 8, before any clock is raised. The FBP mask on the bare board (0x820d38), against Linux's 2 |
| Memory | Message 83, "calculate and set", with a floor that gives 2133 MHz. The first plan's 21-byte message is this one. Unit, client number and figure are chosen after T0 and written down with their source before the code exists: Linux sends its floors in kB/s, a floor in kHz is allowed by the message but we read no sender of it (source). "Set a highest rate" is not sent: mainline Linux never sends it, the message has no way to take a cap back except by naming a higher rate, and the power controller has never gone above 2133 MHz by itself on the bare board. Should it do so in a run, the run is recorded with the rate seen and is not "at the target". A rate set on clock 31 directly is not used: the code on develop may read clock 31 and never set it, and that stays | The power controller. It changes the memory's rate by itself today (measured: 204, 665.6, 2133 MHz) | The boot firmware's tables allow 2133 MHz on the bare board: the power controller went there by itself in case 2 on 2026-12-30, for 48 s, at 38.5 °C at most (measured). 24.83 GB/s there (measured). We never held it there through an answer | The table of rates (message 31). Whether command 2 exists in our firmware (command 1 asks). Which client number we may use, and whether a second client's floor disturbs the firmware's own. Whether a floor holds, and whether it is given up when a floor of zero is sent (assumed to be the way to take it back) |
| CPU | One register write for each working core: the number N for 1420.8 MHz, computed from the answer to message 67 (source), and written only if it is within the answer's lowest and highest and on a step that Linux would use. No message to the power controller sets it. Linux writes the same N for every online core of the cluster; we do the same for each core that S5 starts, before it computes | Hardware with the power controller's help, as the guide says (source); Linux's driver writes the register and nothing else. Not seen on our board: we cannot read the rail | 1420.8 MHz under Linux on this board, on all four cores (measured) | The N that the boot firmware left, for each core. The answer to message 67 for cluster 0. The rate that the two counters show. The exact N: 111 if the step is 12.8 MHz (calculated from Linux's list of rates; not read). What happens to a core that is off when another core's register is written |
| Cores | Started by the firmware call that S5 uses; not part of this decision | | Linux had cores 0 to 3 on, one cluster, each at 1420.8 MHz (measured) | The rate a newly started core has before its register is written |

**Read first (T0).** All of it asks and none of it changes anything: rate, state and "all info" of clocks 41, 304 and 31, and the state of clock 49; round rate of clock 41 for 408, 510 and 612 MHz; "highest rate at the lowest voltage" for clocks 41 and 31; the memory's table (message 31); whether commands 2 and 3 of message 83 exist; message 67 for cluster 0; the N register and the two counters of the working core; the over-current status (message 84); the cut-off temperature (thermal command 4); whether the firmware knows messages 68 and 83 (asked with message 23, which sends neither); in the GPU, once step 10 has started it as today, the two mask registers 0x820c38 and 0x820d38; the state of the I2C controller's reset and of its two pins, if a source for reading them is found. Thermal command 2, which sets a trip, and clock commands 2, 5, 7 and 8 are not among them. Each new message and number gets its row in `sources.md` before it is in the code, and `Request::is_permitted` in `kernel/src/tegra234/bpmp.rs` lets through exactly these.

*Alternative:* raise to the 25 W mode's rates (8 cores, 1497.6 MHz, 408 MHz with four TPCs, 3200 MHz), which is NVIDIA's own budgeted mode. Rejected: Linux did not run there, so no reading of ours covers it, and it would not be like for like with the counted runs.

*Alternative:* keep four TPCs at 306 MHz and call it equal, since units times clock are the same as two at 612 MHz. Kept only as the fallback of owner decision 9: it is not the same clock, and the table would have to say so.

### 14. Why this may go ahead before a meter exists, and where the evidence ends

`orin-ga10b-compute-v1` asks that above 408 MHz, or above UEFI's memory rate, the power of the same load is measured first, "with a meter at the supply, or with the module's sensors in L4T plus an allowance for the rest of the board". The second way now exists: L-power.

**What Linux's reading shows.** At exactly these three rates, with the GPU up to 100 % busy, the module drew 8.04 W at most. Its own input takes 25 W (5 A), and its firmware's alarm is at 25 W on average. That is a third of the limit. It stayed below 50 °C, with no throttle and no over-current event. It is one load on one day: 5 counted runs of about half a second each.

**What it does not show, because the bare board differs.**

| Difference | Which way it goes | What the plan does |
|---|---|---|
| Four TPCs on, where Linux had two | More power in the GPU at the same clock | No clock above 306 MHz with four TPCs. T4 first starts the GPU with two, then raises the clock (owner decision 9) |
| GPUSYS at 918 MHz on the bare board. Under Linux it was not read; the driver is written to keep it at GPC0's rate, which would be 612 MHz | More power in the GPU's shared part, if Linux had it lower | It ran at 918 MHz in every bare-board run so far, and T1 measures that. It is not changed here. Task 8.5 reads it under Linux; then owner decision 16 |
| FBPs: Linux's file switches one off in every mode. What the bare board has on is not read yet | Unknown | T0 reads the GPU's mask. If it differs from Linux's, the question goes to the owner with decision 9 |
| Another load: our kernels are busy about 30 % of the time today, llama.cpp up to 100 % in each look under load. S1 to S6 will raise our share | Less today, more later | The sensor is read in every run at raised rates, not only in the T stages |
| Our working core never sleeps, and nothing switches unused parts of the chip off as Linux does | More idle power | T1 measures idle and both answers before any rate moves |
| Linux looked 2 or 3 times in a run, about 0.3 s apart, and each look is one sample of about a millisecond | A short peak may have been missed, under Linux and by us | Our limits leave room (decision 15). Our looks are the same kind of sample, four times a second: they are a watch on the level, not on peaks. The comparison is asked to look more often (decision 17) |
| No Linux: nothing slows the chip at 99 °C or switches it off at 104.5 °C | Less protection | Our own gate: no new work from 85 °C, stop at 95 °C, power off at 100 °C (`orin-thermal-fan-v1`). The firmware's own slowing at 103 °C and cut-off at 105 °C need no Linux (source), but the cut-off was never tried under our kernel |
| Fan: ours runs at full speed always. Linux's speed was not recorded | Cooler here: 37.8 °C against 49.7 °C (measured); the cause is assumed | Nothing |
| Over-current: the alarms at `VDD_IN` are the firmware's and the hardware's (source). Whether they are armed without Linux is not known; their limits may sit in the sensor, unset (inferred) | Unknown; perhaps no protection | T0 asks (message 84); T1 reads the sensor's two limit registers. We do not count on them either way, and we do not write them |
| Voltage: Linux sets none of the core rails. The power controller has them (source), and for the CPU the hardware sets the voltage with the power controller's help when the rate register is written (source). Nothing we read ties either to Linux | The same as under Linux, as far as the sources say. Not seen on our board | We cannot read a core rail's voltage on the bare board. So every raise is to a rate Linux ran at, by the request Linux uses, with input current and temperature looked at before and after, and the answer compared: a rail that did not follow would most likely show as wrong results, which end the stage |
| The memory at 2133 MHz through a whole answer. On the bare board it was there once, for 48 s, by the firmware's own choice | More power in memory and its controller than in any of our answers so far | T2 is its own visit, before CPU and GPU are raised, and T1's figures stand beside it |
| The meter would also see carrier, fan and stick. The module's sensor does not | Nothing for the module; the supply's load stays unknown | The supply is rated 65 W by the owner's word. Module at 12 W at most (decision 15) plus 10 W for the rest (assumed, as in `llm-host-comparison-v1`) is a third of that |

**So the answer is:** Linux's reading is enough to begin, and not enough to go without looking. It carries the plan as far as the same rates with the same number of GPU units, reached in steps, with the same sensor read on the bare board at every step. That sensor is what stands in for the meter, for the module's share. If it cannot be read on the bare board (T1), no clock is raised and the question goes back to the owner (decision 10 of the owner's list). Above the target nothing changes: meter first.

**What stays a risk and is accepted by going ahead.** The fall back is software on the one working core. If the kernel hangs at a raised rate, nothing lowers it; the rate is one that Linux runs at for hours, the person cuts the power, and the firmware's heat cut-off stands behind (never tried under our kernel). The supply's own load is not measured at all before a meter.

**Nothing is permanent.** Every request is a message to the power controller, a write to the CPU's rate register, or a write to the I2C controller's own registers. None is stored where it outlasts a power cut. The strap message for the TPCs names registers that NVIDIA calls "fuse control": they stand in for the chip's fuse values until the GPU is restarted, and no fuse is burnt by them as far as the sources say; the measured sign is that the bare board has always shown four TPCs after Linux ran with two. Because of the word, the owner decides it by name (decision 9), and the first cold start after it must show four again. For the clocks: a cold start after step 10 has always shown 204 MHz and the 918 MHz preset again (measured). For the CPU's register that is assumed, and the first cold start after T3 checks it. No fuse, no firmware, no stored setting is touched.

### 15. One clock at a time, in steps, with a way back that needs nobody

**Order, from what can be undone most easily to what draws most:** T0 (reads only), T1 (reads the sensor), T2 (a state the firmware already chose by itself on this board), T3 (one core, one step, perhaps a lowering), T4 (first two TPCs at today's clock, which lowers the GPU's power; then the largest rise in power), T5 (all together, then cores). One stage for each boot, named in the stage file. A stage is offered only if the repository records that the one before it passed on the board.

**Steps.** T2 and T3 are one step each, as they are under Linux. T4 goes 306, 408, 612 MHz, which are the rates seen under Linux, and through any rate between them that T0 showed the power controller to give exactly. Before each step "round rate" is asked; if its answer is not the rate of the step, the step is not asked for, since a request that is rounded up would land above the step. After each step: 10 s of case 2's steady launches with the looks, then the next step. A compared pass and the timed answer run only at the last step reached. The person's wait after a burst, which the first plan had for every rate stage, is replaced here by the looks and the fall back; it stays for the stages above the target.

**Looks.** From T1 on, while any rate is above the boot's: `VDD_IN` voltage and current and the temperature at least four times a second, between launches, and each look printed once a second.

**Fall back by itself** (the rate before the stage is asked for again and read back, serial says why, the stage ends as not passed, and no further answer or launch runs in that boot: the fan stays at full speed and serial asks for a power cut) on any of:

| Sign | Value | Basis |
|---|---|---|
| Power or current at `VDD_IN` | above 12 W or 2.4 A in one look | 1.5 times L-power; our margin. Half of the module's 5 A |
| Rise against the step before, same load | more than 3 W | our margin: L-power's whole rise from idle to load was 3 W |
| Voltage at `VDD_IN` | below 4.75 V | Linux read 5.05 V; the firmware's own alarm is at about 4.5 V (source) |
| Temperature | 70 °C or more | our margin: 49.7 °C under Linux, 37.8 °C here. The gate's 85 °C stays above it |
| The sensor | two looks in a row fail | not seeing counts as a limit |
| The power controller | refuses, or reports another rate than the one that "round rate" promised | a refusal is not asked again |
| The answer | a wrong token, or bits that differ in the compared pass | as in every stage. At a raised rate it may mean that a clock or a voltage is not right, so nothing more is run on it |

**Stop and call the person** (no new launch, fan at full speed, a line that says "cut the power"): 4.8 A or 25 W in one look, which is the limit `llm-host-comparison-v1` uses under Linux; 85 °C; or the request to fall back is itself not answered. Above that stand the kernel's power-off at 100 °C and the firmware's cut-off.

A stage that has ended, passed or not, is not started twice in one boot.

The limits are a pure function of the looks and the time, as the temperature monitor's are, so every edge is tested on the PC. The figures are a proposal: owner decision 11. Readings may lower them, not raise them.

*Alternative:* no fall back, only the person at the power. Rejected: a person reads serial slower than four times a second.

### 16. What is built and tested without the board, and what is a visit

**On the PC and in QEMU.** QEMU's stand-in for the power controller (`arch/aarch64/src/thermal_probe.rs`) already answers ping, temperature and one clock. It gets: set and round rate for clock 41 with a list of offered rates; the memory's table and message 83, with a firmware that knows command 2 and one that does not; message 67 and a made-up page for the CPU's registers; messages 84 and thermal command 4; message 68, with a firmware that takes it and one that answers "not permitted"; an INA3221 behind a made-up I2C controller. With these, tests show: every request word for word against its row in `sources.md`; that no rate above the target can be sent, by any line of the stage file (612 MHz for clock 41, 2133 MHz for the memory, the one N for the CPU, 4 cores); that a rounding answer above the step stops the step; that only id 3 with value 0xC can be sent as a strap, and only before the GPU's power is switched on; that no clock above 306 MHz is asked for while the GPU shows four TPCs; that register 0x0F of the sensor is never read and no register of it written; each row of the fall-back table, at its edge, with the old rate asked for again; a power controller that refuses, answers late, or reports another rate; a fall back that is not answered; two stages named at once; a stage whose predecessor is not recorded. None of this shows what the real firmware answers. That is T0.

**Visits.** Each is attended, begins from a cold start, and ends with a power cut. "Ends early" always means: the kernel has fallen back or stopped, serial says why, and the person cuts the power.

| Visit | Stage | The owner sees on serial | Ends when | Ends early when |
|---|---|---|---|---|
| V1 | T0 | A block of lines: rates, tables, the CPU's number and measured rate, alarms, cut-off, the GPU's masks. Step 10 as today after it | The block and step 10's answer are printed | Never by a limit: nothing is changed. A message the firmware does not know is printed as such |
| V2 | T1 | The sensor's configuration and limits once; then `VDD_IN` in volts, amperes and watts once a second: idle, the CPU's answer, the GPU's answer, 60 s of case 2 | Case 2 is over | The sensor does not answer, or its pins are not set: the stage says so, changes nothing more, and no later stage is offered |
| V3 | T2 | The memory's rate asked for and seen, 10 s of load with looks, compared pass, timed answer, the floor taken back, the rate after it | The rates after taking back are printed | A row of decision 15 |
| V4 | T3 | The CPU's rate before, the number written, the rate measured after, looks, the CPU's answer and the GPU's answer | The old number is written back and the rate printed | as V3 |
| V5 | T4, two TPCs at 306 MHz | The strap's answer, the GPU's mask (two TPCs), step 8's compared kernels, then the compared pass and the timed answer, all at 306 MHz, with looks | The timed answer is printed | The strap is refused, or the GPU does not show two TPCs: the GPU is not started in that boot. A wrong result: as V3 |
| V6 | T4, 408 MHz, two TPCs | Round rate's answers, the step, 10 s of load with looks, compared pass, timed answer, 306 MHz again | 306 MHz is read back | as V3 |
| V7 | T4, to 612 MHz, two TPCs | as V6, step by step | as V6 | as V3 |
| V8 | T5 | All three rates at the target, the recorded question, 3 boots | The third boot's answer | as V3 |
| V9 | T5, cores | The CPU-alone answer on 2, 3 and 4 cores, one more for each boot, each core's rate set before it computes | The fourth core's answer | as V3 |

After V3, V4, V5, V7 and V8 the next cold start, without a stage line, must show the rates and the four TPCs of V1. V6 and V7 may be one visit if V6 passed and the owner is still there; each is still its own cold start. If owner decision 9 is answered otherwise, or the strap is refused, V6 and V7 are not run: the GPU stays at 306 MHz with four TPCs, and T5 says so. A visit under Linux, at a time when `llm-host-comparison-v1` has the board there anyway, reads what only Linux can show (task 8.5); it changes nothing on the board.

### 17. Note for `llm-host-comparison-v1`: a setting where SmallAIOS is raised

That change is on another branch with work in flight, so it is not edited here. It needs, by its own update:

- **A fourth setting in its design decision 6,** here called C: Linux as found in its 15W mode (its setting 0, unchanged), SmallAIOS at T5's rates. It answers "which software does more with the same chip" from the other side than B does, and without changing Linux.
- **Its 5 % rule applied to C:** a table of C is "at equal clocks" only if the recorded GPU, memory and CPU rates of both sides lie within 5 % of each other. Beside the rates it must show the TPCs in use on each side, and say "not equal units" if they differ.
- **Its spec requirement on settings** (the one that keeps the 25 W mode's results apart from those "near the rates that SmallAIOS had") gets C as a third kind of result, kept apart from both.
- **Tasks to add there:** (a) `serial` reads our new lines: who set each rate, the rates seen, the TPCs in use, `VDD_IN`; (b) a board task for C: 3 boots on the GPU path and 3 on the CPU path at T5, tables named by the 5 % rule; (c) `check` and `run` record the TPC mask, the FBP mask, the rate of GPUSYS beside that of GPC0, the fan's speed and the cores online in the table heads, and `run` looks at least 10 times a second, so that a peak of the current is less likely missed; (d) its page's first table, which says "not at equal clocks", gets C's table beside it; (e) its design decision 7 says that the module's sensor "has no counterpart on our side": with T1 it has one, so energy for each token can be given for both sides at `VDD_IN`, named as the module's share; (f) its `check`, with root rights and reading only, records under Linux what T0 reads on the bare board: the CPU's list of rates, the memory's table, the GPU's list of rates, channels 2 and 3 of the sensor, its configuration and its limit registers.
- **Setting B** (Linux held down to our rates) stays possible. Whether it is still wanted is owner decision 14.

## Larger models: later work, not promised

The owner wants Granite 1B and 3B, then a model of about 20B, on this board's 16 GB. Nothing below is measured; it is arithmetic on logged values, and each line ends in a question.

**Memory.** Weights take 2 bytes each in BF16, 1 in 8-bit, and about 4.5 bits in the 4-bit form of `llm-operator-contract-v1`. The BF16 sizes are those recorded in `orin-baremetal-llm-cpu-v1`; the others are calculated from them.

| Model | BF16 | 8-bit | 4-bit | In 16 GB |
|---|---|---|---|---|
| Granite 4.0 1B | 3.26 GB | 1.6 GB | 0.9 GB | Would fit, even held twice as today |
| Granite 4.0 Micro (3B) | 6.81 GB | 3.4 GB | 1.9 GB | BF16 only with one copy |
| A dense model of 20 billion weights | 40 GB | 20 GB | 11 GB | Only 4-bit, and only with one copy |
| gpt-oss-20b, as published in 4 bits | | | 13.76 GB | About 2 GB would be left. A mixture of experts, which no code here can run |

"Would fit" is arithmetic on sizes. Nobody has loaded any of them on this board.

So before 3B: weights written to panels straight from the stick, with no second copy in memory. Before 20B: 4-bit weights, which are `llm-operator-contract-v1`'s.

**Speed.** A dense model reads nearly all its weights for each token, so its tokens/s are about the reading rate divided by the model's bytes, and less with everything else a token needs. The table divides and does nothing more. It is no forecast: our kernels have never read more than 0.7 GB of weights, in pages of 4 KiB.

| Reading rate | 3B in BF16, 6.81 GB | 20 billion in 4-bit, 11 GB |
|---|---|---|
| 12.86 GB/s (B-stream, ours) | 1.9 | 1.2 |
| 24.83 GB/s (B-case2, ours) | 3.6 | 2.3 |
| about 81 GB/s (one paper's made-up product on an Orin under Linux, sources table; not ours, and nothing says that we reach it) | 12 | 7 |

For such models the cost of a launch would matter little, and the memory rate and the bytes for each weight would decide. That is why T2 and R3 are in this plan although they gain little for the 350M.

**Loading.** Logged: 195 MB/s from the stick, 158 MB/s for SHA-256, 358 MB/s for the panel copy and its check. At these rates 10 GB would take about 51 s to read and 63 s to check, some two minutes (calculated). SHA instructions of the CPU are not used today.

**What the driver and runtime cannot do yet**
- Weights are mapped in 4 KiB pages. 10 GB would need about 2.6 million entries. Checking the tables took 10.7 ms for 675 MiB; by proportion about 160 ms for 10 GB, above the 100 ms within which the PMU must be looked after.
- A launch takes at most 6272 rows.
- The key/value cache is copied whole at each step: nothing at 44 positions, a large cost at 2048.
- Granite's "H" models need operators that the decoder does not have. A mixture of experts reads only the active experts, and the choice of them must then be made where the weights are.

**Open questions for that work**
- The exact parameter counts and layouts of the models the owner means.
- Whether big pages work on this GPU with our tables, and how the second reader checks them.
- Where the GPU's window for weights may lie for more than a few GB.
- What 4-bit arithmetic costs on the GPU at 306 MHz, and whether the kernel is then limited by the GPC clock.
- Which token reference a quantised model is checked against.

## Owner decisions

**Decided, 2026-12-31:** SmallAIOS is raised to the rates that Linux ran at with llama.cpp ("I think we want to raise ours to match what we did on linux with llama"). This replaces point 3 of the first plan (408 MHz only after a meter) and changes points 1, 2 and 5. Points 9 to 16 are new and follow from it.

1. **A meter for the 19 V side.** Still recommended, but the target no longer waits for it. It is needed for P0, R3, R5, cores 5 to 8, and for any figure about the whole board. A meter at the wall also serves: it reads higher by the supply's loss, which errs on the safe side.
2. **The ceiling above the target.** Still open, and now only for P0, R3, R5 and cores 5 to 8. Recommended as before: 25 W at the meter until the rest's share is measured, then 25 W plus that share and never above 35 W; no stage after a reading above 32 W. Decision 9 has the reasons.
3. *(Replaced by the decision of 2026-12-31.)*
4. **CPU or GPU first.** Recommended: S0 to S3 on the board first, with T0 at S0's visit. The target stages do not wait for them. S4 and S5 are written on the PC meanwhile.
5. **Cores.** Recommended: up to 4 cores for the CPU-alone answer after T1 and T3, one more for each attended boot, the sensor read at each, the GPU's channel idle. Cores 5 to 8 only after P0, with the meter.
6. **Fewer guard checks in the timed answer.** Recommended: bands and ring once for each token; the sign in each row for every launch; the second pass in full. After an independent review.
7. **A bound instead of equal bits in S6.** Recommended: accept, by decision 7.
8. **Tasks move here.** Recommended: yes, by decision 11. With it goes the agreement that the five requirements of decision 12 are changed in their own changes.
9. **612 MHz with how many GPU units, and may we switch two off the way Linux does?** Linux ran two of the four TPCs at 612 MHz. We run four. Four at 612 MHz would be more than Linux ran, no reading covers it, and none of NVIDIA's budgeted modes does it. Linux switches the two off with one message to the power controller before the GPU starts (message 68, "set a strap"). The registers behind it are called "fuse control" by NVIDIA; as far as the sources say they only stand in for fuse values until the GPU restarts, no fuse is burnt, and the bare board has always shown four TPCs again after Linux ran with two. Recommended: yes, send that one message with Linux's value, first at 306 MHz, and 612 MHz only with two TPCs on. If the firmware refuses it, or the GPU does not come up with two, stay at 306 MHz with four, say "not equal clocks for the GPU" in the table, and bring the question back. Not recommended: four TPCs above 306 MHz before a meter.
10. **If the module's sensor cannot be read on the bare board,** or only after changing pin settings that UEFI left. Recommended: then no clock is raised by us and no pin is changed; the question comes back. The one exception we would propose then is to hold the memory at 2133 MHz, which the firmware already does by itself; the owner decides that when it arises.
11. **The limits of decision 15:** fall back at 12 W, 2.4 A, a rise of 3 W in a step, 4.75 V or 70 °C; stop at 25 W, 4.8 A or 85 °C. Recommended: accept. They are ours, set from Linux's reading with room; the owner may set them lower.
12. **If the boot firmware leaves the CPU faster than 1420.8 MHz.** Recommended: lower it to 1420.8 MHz for the comparison's runs, since that is the like-for-like figure and lowering is the safe direction; record both.
13. **One core while the GPU works.** Linux had four cores online in the GPU run. Recommended: keep our rule of one working core beside the GPU; four cores only for the CPU-alone answer. The comparison says so in its table.
14. **Is setting B of the comparison (Linux held down to our rates) still wanted?** Recommended: do C first; keep B as optional. That is `llm-host-comparison-v1`'s to record.
15. **May `check` read more under Linux, with root rights, changing nothing?** The CPU's and GPU's lists of rates, the memory's table, the sensor's other two channels and its configuration. Recommended: yes, at the next visit under Linux; it turns several "assumed" above into "measured".
16. **GPUSYS.** On the bare board this second GPU clock runs at 918 MHz, as the board starts it. Linux's driver is written to keep it at the GPC rate, so it was probably 612 MHz in the counted runs; nobody read it. Recommended: leave it as it is, read it under Linux at the next visit there (task 8.5), and decide then. Lowering it to Linux's rate would be the safe direction for power, but it is a clock our GPU start has never run at another rate. Until then the table says what each side had.

## Risks / Trade-offs

- **A removed check hides a stray write** → decision 3; the second pass keeps all checks; a review before the board.
- **Several starts in one list behave otherwise than one** → the first board run is a compared pass; one group of three before the head's sixteen.
- **A wrong result is found later when results stay on the GPU** → each S6 part is its own stage; the second pass reads every kernel's result back.
- **Timers slow the launch they measure** → S0's answer rate is set beside B-gpu-answer-low; the timers can be compiled out.
- **A core that faults takes the board with it** → QEMU with a core that does not start and one that faults; the fan at full speed on any fatal error, as with one core.
- **A target stage overheats or overloads the module** → Linux's reading at the same rates; the module's sensor read four times a second; a fall back that needs nobody (decision 15); steps; one clock for each boot; a person at the power.
- **Four TPCs draw more at 612 MHz than Linux's two** → no clock above 306 MHz with four TPCs before a meter (owner decision 9).
- **The strap for two TPCs does something we did not read** → one message, one id, one value, the ones Linux sends; first at 306 MHz; the GPU's mask read after it; four TPCs checked at the next cold start; the owner decides it by name.
- **Our GPU start, made for four TPCs, fails with two** → a failure of the start, not of the chip: the GPU is not used in that boot; first run at today's clock with every result compared.
- **The kernel hangs at a raised rate, and nothing falls back** → the rate is one Linux runs at; a person at the power at every run; the firmware's cut-off behind it.
- **The CPU's rail does not follow its rate** → the guide says hardware and firmware see to it, and Linux does nothing more than we do; one step to a rate Linux ran at, only inside the firmware's own range and on Linux's steps; looks before and after; every result compared. Not seen on our board, and named as such.
- **A look at the sensor disturbs it or the bus** → the kernel reads the configuration, the six measurement registers and two limit registers, and writes none; it never reads the register whose reading clears the alarm flags; the configuration and the alarm limits that the firmware set are never written. The I2C controller is set up by us and is gone after a power cut; no pin is changed.
- **The firmware's alarms are not armed without Linux** → asked at T0; our limits lie far below them and do not count on them.
- **The supply is overloaded while the module's sensor reads low** → rated 65 W by the owner; 12 W for the module plus an assumed 10 W for the rest; a meter is still recommended.
- **A stage above the target overheats or overloads** → P0 first, a burst with the meter, the ceiling of decision 9, 85 °C, one change per run, a person at the power.
- **The module draws more than its 5 A while the meter at 19 V still reads below 35 W** → the ceiling counts the whole reading as the module's until the rest is measured.
- **More cores overload the board before anything is measured** → S5 goes to the board after T1 and T3, one core for each run, four at most before a meter.
- **A stage leaves the board changed** → decisions 9 and 14; checked at the next cold start. Nothing is flashed, no fuse is touched.
- **Expected values are taken for promises** → each is marked calculated, inferred or unknown, and the benchmark page prints the logged value beside it.
- **Seven steps are too few** → 3 boots, and the longer question when it exists.

## Migration Plan

1. S0 merges and runs first; nothing else changes with it.
2. Each stage is behind a line of the stage file on the stick. Without the line the image behaves as step 10 does today.
3. Back out of a stage: remove its line, or start the older image.
4. The target stages are behind lines of the same file, one stage for each boot. The limit of 408 MHz in `kernel/src/tegra234/gpu.rs` becomes 612 MHz only together with the fall back of decision 15 and its tests, and a request above 306 MHz is let through only while the GPU shows two TPCs.
5. `orin-ga10b-compute-v1` gets one line under its group 10 that points here. Its own update removes the three tasks when the owner has agreed to decision 8.

## Open Questions

Each is an unknown with the measurement that resolves it. None changes the order of S0 to S3.

| Unknown | Resolved by |
|---|---|
| The split of the 230 us | S0's sums for each part |
| Whether a flush is busy at the first look | S0's count |
| The fixed cost of a launch on the GPU's side | S0's time for each shape, fitted |
| The split of the 17.5 ms among operators | S0's sums for each kind |
| The CPU core's rate under UEFI | S0's addition loop |
| The memory's rate during the CPU-alone answer | S0's line |
| Whether loads of the vector, the TLB, latency or the GPC clock limit the kernel at 2133 MHz | A kernel variant without the vector, in case 2's harness; then T4 |
| Whether small matrices gain from more warps | The time for each shape from S0 |
| Whether the three flushes are needed after a launch | Decision 3's pair of runs |
| Whether a second core starts at EL2 | The first start in task 5.3's board run |
| Granite 350M's number of key/value heads | Read from the model's configuration in S4 |
| Power of the module at any stage | T1, then every stage |
| Power of the whole board | P0 |
| Whether a memory floor holds and is given up again, and which unit and client number it needs | T0 (asks whether the command exists), then T2's first run |
| The memory's table of rates on our board | T0 |
| The CPU's rate after UEFI, and the number N for 1420.8 MHz | T0 |
| Whether the CPU rail's voltage follows N on the bare board as the guide says it does | Not readable on the bare board. T3's compared answers and looks are the only sign. Under Linux (task 8.5) the rails may be visible |
| Which GPC rates the power controller offers between 306 and 612 MHz | T0, round rate |
| Whether the over-current alarms are armed without Linux, and the cut-off temperature | T0 |
| Whether the I2C controller of the sensor is clocked and its pins set after UEFI, and how the sensor is configured | T1's first look; the clock's state already at T0 |
| Whether our firmware takes the strap message for two TPCs from our kernel, and whether our GPU start works with two | T0 asks whether the message is known; V5 sends it, at 306 MHz |
| What GPUSYS was under Linux, and the FBP mask on both sides | Task 8.5 under Linux; T0 on the bare board |
| Whether the sensor's alarm limits are set without Linux | T1 reads the two limit registers |
| Whether anything else uses the sensor's I2C controller while our kernel runs | Not readable. Assumed not; a look that fails counts as a limit |
| Whether two TPCs at 612 MHz give our kernels what four at 306 MHz give | Case 2 at T4's last step |
| The carrier board's own input rating, and the voltage it feeds the module | Its documentation; asked of the owner. `llm-host-comparison-v1`'s first check reads the voltage under Linux |
| How much of the reading at 19 V is not the module's (carrier, fan, stick, losses) | The meter beside the module's own sensor under Linux, fan at full speed |
| Whether the module's firmware slows CPU and GPU at 25 W without Linux | Not planned to be tried; we do not count on it |
| Whether GA10B runs a warp shuffle under our bare launch | The first compared pass of task 16.1's kernel on the board |
| The memory's rate that a request really gives | Case 2's reading rate at T2, beside the power controller's answer |
