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

**The owner's answer of 2026-12-31 to the question of the GPU's units, and a new wish.** Asked "May SmallAIOS send that one message to the power firmware to switch off two of the GPU's four units, tried first at 306 MHz?", the owner answered: "yes you can send two fo fhte 4 units but would liek to get to the full performance within safe power limits to compare." So owner decision 9 is answered yes, within the limits that the question named; the list of owner decisions gives them. The second half is new: after the like-for-like comparison at the target, SmallAIOS is to go on to full performance, with all four units, "within safe power limits", and that is to be compared as well. Decisions 18 and 19 say what "full performance" and "safe" can mean on this board without a meter, and the stages F0 to F5 below plan it. "The full-performance target" below means the rates, units and cores of decision 18; "the target" alone still means what Linux ran at in its 15W mode.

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

**Rules that stand.** From `orin-ga10b-compute-v1` (design decisions 15 and 24): at most 35 W planned at the supply; above 32 W measured, no further stage; no GPC clock above 408 MHz and no memory rate above UEFI's without a power measurement of the same load; one rate per run, and load begins with a short burst; never 1173 MHz; one CPU core while the GPU works; a person at the power for each run; the page tables are the only fence around the GPU. From `llm-host-comparison-v1` (design decision 7): the module's own input takes at most 5 A, about 25 W on a carrier that feeds it 5 V. From the owner: nothing irreversible on the only board, and "we definitely don't want to destroy the chip". The decision of 2026-12-31 changes one of these rules, for the target: decision 14 says which, and why. The owner's answer of the same day extends that change, by the same reasoning and a second reading under Linux, to the rates of NVIDIA's 25W mode and no further: decision 18.

**That change's power figures are calculated, not measured:** 24 W for Granite at 306 and 204 MHz, 33 W with the memory at 3199 MHz, 33 to 38 W with the GPU at up to 918 MHz as well. They come from another board's figures. T1 replaces them for the module, and P0 for the whole board once a meter exists.

## Hardware claims and their sources

Looked up again on 2026-12-31. None of it was measured on our board.

| Claim | Source | What it does not say |
|---|---|---|
| The Orin NX module takes at most 5 A at its input. Under Linux its firmware slows CPU and GPU at 25 W on average and at 30 W for a moment | [NVIDIA forum, staff answer](https://forums.developer.nvidia.com/t/vdd-in-voltage-issue-about-orin-nx-16g-with-super-mode/321245); [Jetson Linux guide r36.4, power and performance](https://docs.nvidia.com/jetson/archives/r36.4/DeveloperGuide/SD/PlatformPowerAndPerformance/JetsonOrinNanoSeriesJetsonOrinNxSeriesAndJetsonAgxOrinSeries.html) | Whether that slowing is active without Linux. We do not count on it |
| NVIDIA's table of supported modes for the Orin NX 16 GB has four columns: MAXN (power budget "n/a"), 10W, 15W (the default) and 25W. The 25W mode is the highest with a power budget: 8 cores at up to 1497.6 MHz, 4 TPC, GPU at up to 408 MHz, memory at up to 3200 MHz, or 3199 MHz with the developer kit's flash configuration (the table's second footnote). MAXN: 8 cores, 1984 MHz, 4 TPC, GPU 918 MHz. There is no 40W column for this module in this release. Looked up again on 2026-12-31 for decision 18 | the same guide, "Supported Modes and Power Efficiency" | The power of our load in any mode. Our CPU rate under UEFI is not known |
| NVIDIA on MAXN: "The MAXN mode is an unconstrained power mode that allows a maximum number of cores and clock frequency". It "does not guarantee the best performance for all use cases because hardware throttling is engaged when the total module power exceeds the TDP budget", so it is "not the maximum performance mode"; the guide calls it an experimental mode for trying clock settings and making custom modes | the same guide, the same section | Nothing says MAXN harms the module. What keeps the module within its budget in MAXN is the hardware throttling of the next rows, and whether that is armed without Linux is not known |
| The modes of our board, from its own `/etc/nvpmodel.conf`: MAXN (0): 8 cores, no limit for CPU, GPU or memory, 4 TPCs (mask 240). 10W (1): 4 cores, 1190.4 MHz, GPU 612 MHz, 2 TPCs, memory 2133 MHz. 15W (2, the default): as L-cpu, L-gpu, L-units above. 25W (3): 8 cores, 1497.6 MHz, GPU 408 MHz, 4 TPCs (mask 240), no limit for the memory. No 40W and no MAXN_SUPER: the flash is not a "Super" one | `llm-host-comparison-v1`, `docs/benchmarks/llm-hosts-orin-nx.md` on its branch, "The visit of 2026-12-31" (read on our board, measured) | What Linux runs at in the 25W mode under our load: the file gives highest rates, not the rates in use. Nobody has run the board in that mode |
| Seeed tells owners of a J4011 or J4012 not to use MAXN SUPER (40 W, GPU 1173 MHz): the carrier's cooling is not enough and the module may be damaged for good | [Seeed wiki, J401 flash page](https://wiki.seeedstudio.com/reComputer_J4012_Flash_Jetpack/) | Anything about standard MAXN |
| The memory rates that can be held on an Orin NX are 204, 665.6, 2133 and 3199 MHz; another request is rounded up without an error. Under Linux a held rate is overridden by the bandwidth manager unless that is halted, and the read-back still shows the rate asked for | [arXiv 2606.16106](https://arxiv.org/html/2606.16106v2), Orin NX 16 GB, L4T 36.4.3 | How our 21-byte message behaves. That paper uses the power controller's debug interface |
| With the memory at 2133 instead of 3199 MHz, a made-up product limited by memory took 44.5 % longer on an Orin NX; decoding with a 1.5B model 18.7 % longer. The made-up product read about 81 GB/s | the same paper, under Linux with ONNX Runtime and llama.cpp | Our kernels' rate. We logged 24.83 GB/s at 2133 MHz |
| One report of an AGX Orin whose power controller stopped in memory training during restarts; the reporter asks whether a limit of 2133 MHz avoids it | [NVIDIA forum](https://forums.developer.nvidia.com/t/jp-7-2-1-hangs-jetson-agx-orin-during-a-reboot-stress-test/385171) | That a rate request caused it. Another board, another release |
| A warp shuffle passes a value between the 32 threads of a warp without shared memory | [CUDA guide text, "Warp Shuffle Functions"](https://cloud.tencent.com/developer/article/1173233) (a copy of NVIDIA's text; NVIDIA's own page was not reached) | Anything across warps. Whether GA10B runs it under our bare launch |
| The 15W mode of the Orin NX 16 GB: 4 cores at up to 1420.8 MHz, 2 TPC, GPU at up to 612 MHz. It is the default mode. The 25W mode has four TPCs and at most 408 MHz; only MAXN, which has no power budget, has four TPCs at more. So none of NVIDIA's budgeted modes runs four TPCs at 612 MHz | the same guide, and the copy of `/etc/nvpmodel.conf` from our board (measured there: `CPU_A78_0 MAX_FREQ 1420800`, `GPU MAX_FREQ 612000000`, `TPC_PG_MASK 252`, cores 4 to 7 off, `EMC MAX_FREQ -1`, `DEFAULT=2`; 25W: `TPC_PG_MASK 240`, `GPU MAX_FREQ 408000000`) | The guide's table gives 3200 MHz for the memory in this mode; our board showed 2133 MHz |
| The power controller (BPMP) has the SoC's core rails under its direct control: VDD_CORE, VDD_CPU, VDD_GPU, VDD_CV; they are set up from its own device tree. It also writes most clock registers. For the CPU: "Hardware, with the assistance of the BPMP firmware, ensures that the CPU voltage is appropriate" for the rate asked for | the same guide | Which rail moves by how much at which rate. That it is the same without Linux: nothing in the guide ties it to Linux, but on the bare board we have only seen our own GPC request for 306 MHz accepted and read back |
| Heat limits of the Orin NX: Linux slows down at 99.0 °C and switches off at 104.5 °C; the power controller slows down at 103.0 °C and cuts off at 105.0 °C | the same guide; `orin-thermal-fan-v1` read the 105.0 °C cut-off from the power controller on our board | That the cut-off works under our kernel: it was never tried |
| Limits at the module's input, set for `VDD_IN`: 25 W on average (alarm OC2, CPU and GPU slowed to 50 %), 30 W for a moment (OC3, 87.5 %), under-voltage at about 4.5 V (OC1). The guide's table gives 25 W as this module's "TDP budget" and says the two limits are set on `VDD_IN`, which it calls the total module power, so that the module does not exceed that budget. The slowing is done in hardware ("hardware-based clock throttling on the GPU and CPU"); "the soctherm driver in the BPMP firmware handles any interrupts resulting from these events", and "the host OS is not notified". Under Linux the two current limits can be changed through the sensor's files, and the guide warns: "Do not modify any INA3221 sysfs node value. Modifying these values can result in damage to the device" | the same guide, "Software-Based Power Consumption Modeling" and "Hardware Throttling"; looked up again on 2026-12-31 | Who writes the limits when Linux is absent. If they sit in the sensor's own limit registers (inferred from the last sentence), they may be unset on the bare board: those registers start at full scale, which never alarms (TI's data sheet). T0 asks the power controller, T1 reads the sensor's two limit registers. We count on no alarm |
| The module has a 3-channel INA3221 power sensor at I2C address 0x40: channel 1 `VDD_IN` (the whole module), 2 `VDD_CPU_GPU_CV`, 3 `VDD_SOC`; each with a 5 milliohm shunt, on the I2C controller at 0x0c240000 (clock 49, parent 102, and a reset of its own). **It is not alone on that bus:** NVIDIA's own carrier has a USB-C controller, FUSB301, at address 0x25 there. Our kernel addresses 0x40 only and scans nothing | the same guide; Linux v6.12 `tegra234-p3767.dtsi` lines 86 to 112, `tegra234.dtsi` lines 3852 to 3869, `tegra234-clock.h` lines 111 and 205; for 0x25 NVIDIA's device tree of r36.4.4, `tegra234-p3768-0000+p3767-xxxx-nv-common.dtsi` lines 193 to 232 | What Seeed's carrier has on this bus (task 8.5). Whether that controller's clock and pins are ready after UEFI. Whether any firmware uses the controller while our kernel runs (assumed not: Linux drives it as an ordinary controller of its own) |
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
- After that, SmallAIOS at the rates, units and cores of the highest mode for which NVIDIA states a power budget for this module, so that full performance can be compared as well, within the module's own documented limits.

**Non-Goals:**
- A promise of any speed. Expected values are calculations until a board has logged them.
- Quantised weights, tensor cores, other models, the open assembler.
- Any change that outlasts a power cut.
- Any rate, number of GPU units or number of cores above what Linux was measured at on this board in a mode with a power budget. NVIDIA's unconstrained MAXN mode is not part of "full performance" here (decision 18).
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
| S5 | More CPU cores for the CPU-alone answer (tasks 5.3, 5.4 of `orin-baremetal-llm-cpu-v1`) | B-cpu-prompt 12.39, B-cpu-answer 6.08 | Answer between about 8 and 14 tokens/s with 7 workers, calculated: one core reads the 0.70 GB of a step in about 147 ms (164 ms less the 17.5 ms above; inferred), 4.8 GB/s. More cores cannot read faster than the memory gives: 12.86 GB/s were logged at 665.6 MHz (B-stream), and at 204 MHz about 6.5 GB/s are possible by calculation. The memory's rate in the CPU's answer was never logged. Prompt: unknown until S0 gives the operators' share | Bits equal: only whole rows are shared out, each row is summed on one core in the same order | QEMU first. On the board up to 4 cores, which is L-cores, after T1 and T3, one core more for each attended run, the module's sensor read at each. Cores 5 to 8 are stage F5; decision 8 |
| S6a | Residual add and RMS norm on the GPU, results stay there | The CPU's 769 ms of B-pass, about 18 % | Unknown for each part alone; S0 gives each kind's share | Add: bits equal. Norm: stated bound for each result (other order of the sum, rsqrt). Reference tokens, logit distance printed | Reductions on the GPU: decision 6 |
| S6b | The MLP's activation on the GPU | as S6a | as S6a | Stated bound (exp), reference tokens | S6a |
| S6c | Rotary positions, attention and the key/value cache on the GPU | as S6a | as S6a | Stated bound, reference tokens; the cache on the GPU compared with the CPU's in the second pass | S6b |
| S6d | Embedding, head and the choice of the token on the GPU | 100,352 logits read back for each token today | Unknown | The chosen token equals the CPU's choice from the same logits; logits read back in the second pass | S6c |
| S6e | One submit for a token | 113 submits for a step after S2 | Unknown. The GPU's time for the moved operators was never measured, so no figure for the whole is given. A lower bound, not a forecast: the kernels' reading alone is about 1320 ms of B-pass today, and about 360 ms if S3 reads the weights 12 times and not 44 (inferred) | Reference tokens; second pass compares every kernel's result | S6d |

In every S6 part the second pass works as in step 10: the CPU computes each kernel's result from the inputs that the GPU had, read back, and its results are only compared with, never used. So a bound is for one kernel and does not have to cover what earlier kernels added.

### What each stage can win at most, after V3

Calculated on 2027-01-01 from one boot with the memory held at 2133 MHz (V3, `docs/benchmarks/granite-orin-speed.md`, "Where the time of a GPU answer goes"). The timed answer took 3541 ms: 1106 in launches, 1662 beside them, 773 the rest. Prompt 2843 ms, 13.0 tokens/s; answer 658 ms, 10.6 tokens/s. Linux's llama.cpp: 52 ms and 394 ms for the same tokens.

**Each figure is a bound for that stage alone and no forecast.** A stage cannot win more than the part that it touches. Two bounds must not be added where they touch the same part: S1, S2 and S3 all shorten the 1662 ms, and S4 and S6 both the 773 ms. The fixed cost of a launch between doorbell and mark is taken as 65 us, which is a weak figure.

| Stage | Touches | At most, in ms of 3541 | Prompt, answer at that bound | Basis |
|---|---|---|---|---|
| S0 | nothing | 0 | as today | It measures the split that S1 and S4 need |
| S1 | beside the launches | 1662 if all of it went; **910** at the goal of 100 us | 17.7 and 13.9 at the goal | 7,520 x 121 us |
| S2 | beside, and the fixed cost | 739 | 16.5 and 13.6 | 2,584 submits fewer x 286 us, as if a product in a group cost the CPU nothing, which it does |
| S3 | the prompt's launches | **1973** | 42.5, answer unchanged | 5,376 launches fewer x 286 us, and the weights read 5 times and not 37, as if memory alone limited the kernel |
| S4 | the rest | 733 | 16.2 and 14.5 | as if the CPU's operators cost nothing. Too high: the rest also holds the looks after the PMU between launches, which S4 does not touch. S0 prints their share |
| S5 | the CPU-alone answer | 0 for the GPU's answer | | one core works beside the GPU (point 13) |
| S6 | the rest, and with S6e everything beside | 733 for S6a to S6d; with S6e 2395 | | the moved operators then cost time on the GPU; how much was never measured |
| T3 | the CPU's rate | **a loss of up to 965** | 10.3 and 8.3 | 1984 to 1420.8 MHz: 1.40 times the time for the 2435 ms that are the CPU's |
| T4 | the launches | 553 at 612 MHz | 15.5 and 12.5 | two units at twice the clock do as much arithmetic as four; at most the part that goes with the clock alone halves |
| T5 | T2 to T4 together | a loss of 412, if both bounds above came true | 11.7 and 9.4 | for the like-for-like table, not for speed |

What follows from it:

- **The answer can come near Linux's rate without any clock.** S1 at its goal and S2 together leave about 420 ms, 16.7 tokens/s (calculated: 791 submits at 100 us, 165 ms in launches, 176 ms the rest). Linux needs 394 ms. What is missing would be S4's or T4's.
- **The prompt cannot without S3 and S6.** With launches that cost nothing the rest alone holds it at 66 tokens/s. Linux has 710.
- **T3 makes the bare board slower,** since two thirds of the time are the CPU's.
- **For larger models the order turns.** A model ten times as large has about ten times the reading for each token and not ten times the launches. Then the 28 ms in launches of an answer token become the largest part, and T4, the full-performance stages F2 and F3, and 4-bit weights count most ("Larger models" below).

**Recommended order.** S0, S1, S3, S2, S4, then S6. Beside it, as visits allow, T4 with two units. T3 last, directly before T5, and only for the comparison's runs. Two reasons: S0 to S4 need no owner's decision on a rate, and each touches a larger part than T4. S3 before S2, because S3 takes away most of the launches that S2 would group; S2 stays worth it for the answer. As built, the record asks for T3 before T4 (`Stage::before`): turning that round is owner decision 25.

### Target stages: up to the rates Linux ran at, one clock at a time, attended

New with the decision of 2026-12-31. They need no meter: decision 14 says what stands in for it. They do not wait for S1 to S6 and do not change them; T0 can share S0's visit. Each ends by itself and leaves nothing behind after a power cut.

| Stage | What | Starts from | Target, and its basis | Limit | Way back |
|---|---|---|---|---|---|
| T0 | Read and print. No request that changes anything | The rates of B-rates; the CPU's rate, the tables and the firmware's limits unknown | No gain. The list of decision 13, "read first" | Nothing can be exceeded | Nothing changes |
| T1 | Read the module's own sensor on the bare board: `VDD_IN` voltage and current, idle, in the CPU's answer, in the GPU's answer and in 60 s of case 2, at today's rates. Also, once, its configuration and channel 1's two limit registers | Nothing measured on the bare board. L-power under Linux: 1.0 A idle, 1.59 A at most | A figure for each; no gain. It is the first power figure of our own load | The limits of decision 15 apply from here on | Nothing is written to the sensor. To reach it the kernel asks for the I2C controller's clock, releases its reset and sets the controller up; all of that is gone after a power cut. No pin setting is changed: if the pins are not set, the stage stops and says so |
| T2 | Hold the memory at 2133 MHz with a floor (was R1, and task 10.1 of `orin-ga10b-compute-v1`). No request names a higher rate | 204 to 665.6 MHz and B-stream, 12.86 GB/s | L-memory. Reading rate about 1.9 times B-stream, as in B-case2, where the power controller chose this rate by itself on the bare board. Tokens/s unknown | Decision 15 | The floor is taken back; then a power cut |
| T3 | The working core at 1420.8 MHz; later each further core as S5 starts it | Unknown until T0. If the boot firmware leaves a higher rate, this stage lowers it | L-cpu. Gain or loss unknown until T0 | Decision 15. Only the one number N that gives 1420.8 MHz, and only if it lies within the firmware's own lowest and highest and on a step that Linux would use | The N read at T0 is written back; then a power cut |
| T4 | The GPU with two TPCs, as Linux had (owner decision 9), in three parts, each its own visit: started with two TPCs at 306 MHz, no clock raised; then the GPC clock at 408 MHz; then at 612 MHz. A rate is asked for only if the power controller's rounding gives exactly that rate | 306 MHz with four TPCs (B-rates) | L-gpu and L-units. Unknown, measure first: case 2 at each part | Decision 15, at every part. Never above 612 MHz. With four TPCs never above 306 MHz | 306 MHz is asked for again; then a power cut, after which the GPU shows four TPCs again |
| T5 | All three at the target in one boot, the recorded question, 3 boots; then the CPU-alone answer on up to 4 cores (S5) | T2, T3 and T4 each passed alone | The figures for the comparison's new setting (decision 17) | Decision 15 | As T2 to T4 |

### Full-performance stages: up to the highest mode with a power budget, after T5, attended

New with the owner's answer of 2026-12-31. Decision 18 says why the full-performance target is NVIDIA's 25W mode and not MAXN; decision 19 has the limits. They need no meter, for the reasons of decision 18, and they need a reading under Linux in that mode first (F0). None is offered before T5 is recorded, passed or ended at a lower step with its reason, and before owner decisions 17 to 19 are answered. The first plan's R3 (memory at 3199 MHz) is F3 here, and its "cores 5 to 8 after the meter" is F5.

"L25-…" names what F0 will measure under Linux in the 25W mode. None of it exists yet. The table's rates are that mode's highest rates from the board's own file; the rate a stage asks for is the one Linux was seen at under load, and never more than the table's.

| Stage | What | Starts from | Target, and its basis | Limit | Way back |
|---|---|---|---|---|---|
| F0 | Under Linux, in its 25W mode, which the owner switches on with `sudo` and takes back: the comparison's counted run of the same model and question on the GPU, and the same answer on the CPU alone with 8 threads, each with looks at `VDD_IN`, temperature, rates, units, cores and the over-current counters | L-power and the other L values, which are of the 15W mode | L25-gpu, L25-units, L25-memory, L25-cpu, L25-cores, L25-power for both runs, L25-heat, L25-speed. No gain: it is the reading the later stages rest on | The comparison's own: it stops a host at 25 W for 5 s, 4.8 A or 85 °C | `sudo nvpmodel -m 2`, the mode the board was found in; `check` must then show the first look's mode and limits |
| F1 | The working core at L25-cpu | 1420.8 MHz of T3 | 1497.6 MHz by the mode's table: 76.8 MHz above the target. Gain unknown; the rates differ by about 5 % (calculated) | Decision 19. Only the one N that gives L25-cpu, within the firmware's lowest and highest and on Linux's steps, as T3 | The N read at T0 is written back; then a power cut |
| F2 | The GPU with all four TPCs at 408 MHz: started as the bare board starts it today, with no strap message, then one step from 306 MHz | 306 MHz with four TPCs (B-rates); T4's two TPCs at 408 and 612 MHz | L25-gpu and L25-units: 408 MHz with four by the mode's table. Unknown, measure first: case 2. Four units at 408 MHz are a third more units times clock than two at 612 MHz (calculated), which says nothing about kernels that wait for memory | Decision 19. Never above 408 MHz with four TPCs. "Round rate" must give exactly 408 MHz | 306 MHz is asked for again; then a power cut |
| F3 | The memory held at L25-memory, and only if that is above 2133 MHz (was R3) | 2133 MHz of T2 | 3199 MHz by the mode's table and the paper's list of rates; what Linux uses in this mode under our load is not known before F0. Unknown on our board. One paper measured 44.5 % more time at 2133 than at 3199 MHz for a made-up product limited by memory, on an Orin NX under Linux (sources table) | Decision 19. Only a floor that gives exactly a rate of T0's table. The power controller must still answer after the stage (one report of a hang in memory training on another board, sources table) | The floor is taken back; then a power cut, after which a cold start shows the rates of B-rates |
| F4 | F1, F2 and F3 together in one boot, the recorded question on the GPU path with one working core, 3 boots | F1 to F3 each passed alone | The figures for the comparison's setting D (decision 17) | Decision 19 | As F1 to F3 |
| F5 | The CPU-alone answer on 5, 6, 7 and 8 cores at F1's rate, one more for each attended boot, the GPU's channel idle | 4 cores of T5 (S5) | L25-cores: 8 online. The calculation of S5: between about 8 and 14 tokens/s for the answer with 7 workers, limited by the memory's reading rate | Decision 19, with the CPU-alone run of F0 as the reading it rests on | The next boot: cores are started in each boot anew |

A stage of this table whose L25 value does not differ from the target's is not run: if Linux is seen at 2133 MHz in the 25W mode, F3 is recorded as "not above the target under Linux" and the memory stays at T2's rate.

### Power measurement with a meter, then what lies above every mode with a power budget: separate, attended, later

Nothing here is needed for the target or for the full-performance target. R1, R2 and R4 of the first plan are now T2 and steps of T4, and R3 is F3; their names are not used again.

| Stage | What | Starts from | Expected, and its basis | Limit | Way back |
|---|---|---|---|---|---|
| P0 | Measure the power of the present load with a meter at the 19 V side: idle, the CPU's answer, the GPU's answer, 60 s of case 2, each beside the module's sensor. Run at whatever stage is the last passed one when a meter exists | The sensor's readings, which leave out carrier, fan and stick | A figure for each; no gain. The difference to the sensor is the share that is not the module's: the carrier's own draw and its converter's loss, the fan, the stick. It also gives the supply's margin against its rated 65 W | The ceiling of decision 9. Above it: stop, and no R stage | Nothing changes |
| R5 | Anything above the full-performance target, which is NVIDIA's unconstrained MAXN: the GPC clock above 408 MHz with four TPCs, up to 918 MHz; the CPU above L25-cpu, up to 1984 MHz | F4 | Unknown, measure first | Not planned in detail and not offered by any image of this change before owner decision 21 is answered. Then: the ceiling of decision 9 at the meter, a burst of at most 10 s first, the limits of decision 19 at the module's sensor, 85 °C. Calculated in `orin-ga10b-compute-v1` at 33 to 38 W at the supply; if the reading before it leaves no room, it is not run | The rate before is asked for again; then a power cut, after which a cold start shows the rates of B-rates |

R5 is run only if P0 and F4 have recorded power figures, a reading under Linux in MAXN exists for the same load, the owner has decided it by name after seeing them, and the figure before it leaves room below the ceiling for the stage's allowance. The allowance is the whole increase that `orin-ga10b-compute-v1` calculates for its kind (5 W for the GPU up to 918 MHz), until readings of our own replace it. After a reading above 32 W at the meter there is no further stage, as `orin-ga10b-compute-v1` rules. The burst is how "the power of the same load is measured first" is met with a meter: 10 s at most, the person reading, the hand on the power. Why R5 keeps the meter when the F stages do not: decision 18.

## Decisions

### 1. Measure before thinning
S0 lands alone and changes nothing else. Without it S1 and S2 would be judged by guesses: the split of the 230 us is unknown, and so is the fixed cost of a launch.

S0 prints, for the timed answer and for the second pass:
- for each launch part, the sum of microseconds: preparing, waiting for the mark, each of the three flushes, reading results back, looking beside them, looks after the PMU and error registers;
- how many flushes were busy at the first look;
- for each kind of CPU operator, the sum of ticks around it (for the timed answer only: in the second pass the CPU also computes every product to compare it);
- the mean time of a launch for each of the five shapes;
- the CPU core's rate, from a loop of dependent additions against the counter;
- the memory's rate at each answer, on the CPU path as well.

The last two are also planned in `llm-host-comparison-v1`. Whichever change lands first writes them; the other uses them.

*Alternative:* thin first and compare whole-pass times. Rejected: one figure cannot say which removed check paid.

### 2. Speed is counted as the comparison counts it
Prompt rate is prompt tokens divided by the time until the first answer token is known. Answer rate is the answer tokens after the first, the end included, divided by the time between first and last. These are the definitions of `llm-host-comparison-v1`, and B-gpu-prompt and B-gpu-answer already follow them. Each stage's figure is the median of at least 3 boots, with lowest and highest. S0 is the exception, with one boot (changed from three on 2027-01-02, after its review): it claims no speed, and its split is a mean over 7,520 launches within the boot. Two boots without it already show how little the totals move: prompt 10.75 and 10.71, answer 8.38 and 8.41 tokens/s, 228 and 231 us beside a launch. Its figures are marked as a single run, as the spec's "One boot only" asks, and how much the single parts differ between boots is not known. Two more boots follow only if the parts do not add up, a rate is more than 2 % from those two boots, or the time beside a launch more than 5 % (margins chosen by the reviewer). Seven steps are few; once that change's longer question exists, each stage runs it as well, and the 7-step figure is called provisional.

Each result carries GPC, memory and CPU rates, the number of cores, the highest temperature, and the power: from T1 on the module's input as its own sensor reads it, and the meter's reading as well in every run made once a meter exists, each named by where it was read. A value not measured is written as "not measured".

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
- **More cores draw more power, and nobody has measured how much on the bare board.** Under Linux four cores were online at 1420.8 MHz while the module drew 8.04 W at most (L-cores, L-power), but llama.cpp kept the model on the GPU, so that says little about four busy cores. Here the board run of S5 comes after T1 and T3: up to four cores, which is what Linux had, one core more for each attended boot, the module's sensor read at each count, the limits of decision 15, the existing temperature gate. Each started core gets the target's N in its own rate register before it computes, as Linux does for every online core. Cores 5 to 8 are above the target and belong to full performance: they are stage F5. They wait for a reading under Linux of the CPU-alone answer on 8 cores in the 25W mode (F0), for F1, and for the limits of decision 19; no longer for a meter. The way back is the next boot: cores are started in each boot anew.

### 9. Rates are asked for in one boot and are gone at the next
This holds for the target stages, the full-performance stages and R5 alike. A line in a file on the stick names the stage, as the step file does today. Without it no rate is asked for. The request is a message to the power controller, or for the CPU one register write, and is held nowhere that keeps it without power. The first cold start after each rate stage checks this: memory 204 MHz as the board starts, and GPC 306 MHz after our own first request (its preset is 918 MHz with the clock off), as in B-rates.

**The ceiling at the meter, for P0 and R5.** The target stages and the full-performance stages have their own limits at the module's sensor (decisions 15 and 19) and do not wait for this figure; once a meter exists, it is read in their runs too and the ceiling applies to them as well. A meter at the 19 V side reads module, carrier, fan and stick together. Two limits count: the 35 W of `orin-ga10b-compute-v1`, and the module's own input of 5 A, about 25 W at 5 V, which that plan did not know. The owner's supply of 65 W (rated) removes neither. Our meter cannot tell the module's share from the rest. So until the rest's share is measured, the ceiling at the meter is 25 W, as if all of it were the module's. That errs on the safe side. Once the rest is known (under Linux, the meter beside the module's own sensor, fan at full speed; a visit of `llm-host-comparison-v1` can do it), the ceiling is 25 W plus that share, and never above 35 W. This is our proposal; the figure is the owner's (decision 2), and task 15.3 writes it here with its date.

The image offers R5 only if the repository records a power figure for the stage before it, at the sensor and at the meter. The run begins with a burst of at most 10 s with the meter read by the person at the board; above the ceiling the power is cut and the stage is recorded as not run. The stage also ends itself at 85 °C, on a refusal by the power controller, and on any wrong token. A refusal is not asked again. At its end the stage asks for the rate before, and the power is then cut, as after every passed GPU step.

Each rate and the message that asks for it enter the code only with a row in `orin-ga10b-compute-v1`'s `sources.md`, as that change rules for every power controller constant.

The power controller moves the memory rate by itself today. Whether our request holds it, and whether it then falls again when the load ends, is not known; T2's first run says. Under Linux a held rate was seen to be overridden while its read-back still showed the rate asked for (sources table). So the rate that counts is the one measured: T2 is called by the rate that the reading rate of case 2 fits, and not by the power controller's answer alone.

The first plan kept even the 408 MHz that the standing rule permits behind the meter (its owner decision 3). The decision of 2026-12-31 replaces that: decisions 13 to 15. The owner's answer of the same day takes the memory at 3199 MHz, four TPCs at 408 MHz and cores 5 to 8 from behind the meter and puts them behind a reading under Linux in the 25W mode instead: decisions 18 and 19.

### 10. The GPU is never silently replaced
A failed launch, a late mark, a closed gate or a result outside its bound ends the answer. The CPU does not finish it. `llm-operator-contract-v1` binds each kernel to a back end from an ordered list when a session is made. That is no contradiction as long as it happens before the answer and is told: the list decides once, serial says what it decided, and nothing changes hands afterwards. Beside each answer serial names, for each kind of operator, whether the CPU or the GPU did it, and how many of each. An image that would run a stage on the CPU because the GPU part is missing does not offer the stage.

### 11. What moves from `orin-ga10b-compute-v1`

| Its task | Here |
|---|---|
| 10.1 memory rate message | T2, task group 10 |
| 10.1a several vectors in one pass | S3, task group 4 |
| 10.2 memory rate, GPU rate | T2, T4; for full performance F2, F3; above that R5 |
| 10.2 batched prompt | S3 |
| 10.2 tensor cores | Not planned: decision 5 |

That change's task 8.1 (power plan) stays there and is closed by T1's figures for the module, and by P0's for the whole board when a meter exists. Its tasks 7.6 and 11.x stay.

### 12. Requirements of other changes that this one touches

Their specs are not in `openspec/specs/` yet, so this change cannot carry a delta for them. Each is changed in its own change, by its own update, before the stage that needs it runs on the board (tasks 3.4, 4.4, 12.4 and 14.4).

| Requirement of `tegra234-gpu-compute` | It says | Stage | What is asked |
|---|---|---|---|
| Products that nobody compares have a sign of their own | After the mark of each launch the memory beside the results is as before | S1 | In the timed answer the bands are compared once for each token; owner decision 6 |
| Memory of a launch is used again only when it has ended | The second reader compares the new content and all entries of the ring before the doorbell | S1 | The new content for every launch as today; the unchanged entries once for each token; owner decision 6 |
| A result counts only when it is in memory | A launch is finished when its writes are visible to the CPU | S1, task 3.6 | Unchanged unless the pair of runs shows that the three flushes are not needed; then its wording names what makes the writes visible |
| Launches obey the temperature rules | The gate is asked between launches; no second launch runs at the same time | S2 | The launches of a group run one after another on the one channel. The gate is asked before the group, and a group is planned for at most 1 second |
| Load stays within the power supply | 35 W at a 19 V, 2.34 A supply; one core while the GPU works; above 408 MHz or UEFI's memory rate the power of the same load is measured first, with a meter or with the module's sensors in L4T plus an allowance | T2, T4, F1 to F5, P0, R5 | The supply's figure is corrected to the owner's 19 V 3.43 A, rated. The 35 W and the one core stay. The module's 5 A is added. For rates up to the target, and then up to the full-performance target, the measurement is Linux's reading in the mode that has those rates, together with the module's sensor read on the bare board at every step (decisions 14 and 18); the 35 W are then a calculated figure, the sensor's reading plus the allowance, and are named as such. Its constant for the highest GPC rate becomes 612 MHz with two TPCs and 408 MHz with four, with rows in `sources.md`, and message 68 gets its rows there. Above the full-performance target the meter stays |

`baremetal-llm-generation` (of `orin-baremetal-llm-cpu-v1`) is tightened only: S5 on the board waits for T1 and T3 up to four cores, and for F0 and F1 above four.

### 13. The target is what Linux ran at, and nothing above it

| | Linux, 15W mode (measured) | Bare board today | Target |
|---|---|---|---|
| GPU core clock (GPC0) | 612 MHz under load, two of four TPCs | 306 MHz, four TPCs | 612 MHz, never more, and only with two TPCs (owner decision 9) |
| GPUSYS clock | Not read. Linux's driver is written to keep it at GPC0's rate | 918 MHz, as the board starts | Left as the board starts it, until it was read under Linux (owner decision 16) |
| Memory | 2133 MHz throughout | 204 to 665.6 MHz, the power controller's choice; 2133 MHz once, in case 2 | Held at 2133 MHz by a floor. No cap is sent |
| CPU | 1420.8 MHz, the same for all four cores | **1984 MHz**, the working core (measured at V1, 2027-01-01: `CPU: rate register reads 0x9b, N = 155, which is 1984000 kHz`); the other cores were not read | 1420.8 MHz for each working core, also if that is lower than what the boot firmware leaves. On this board it is lower: owner decision 12 |
| Cores | 4 online | 1 | 1 while the GPU works, as the standing rule says; up to 4 for the CPU-alone answer |

A table of the comparison is called "at equal clocks" only if each of our three rates, as seen, lies within 5 % of Linux's (that change's rule). So a stage that ends at a lower step is recorded with the rate it reached and is not called by the target.

**How each rate is set without Linux.** "Source" rows are in the sources table above; "measured" is on our board; "assumed" is our reading and is checked at T0 or at the stage.

| Rate | How | Who moves the voltage | Known, and how | Not known; read from the board first |
|---|---|---|---|---|
| GPU core clock | The clock message "set rate" for clock 41 (GPC0), after "round rate" has said what the request would give. The code on develop sends both already, limited to 408 MHz (`kernel/src/tegra234/gpu.rs`, `GPC_MAX_MHZ`) | The power controller: it has VDD_GPU under its control (source). We send no voltage request and have none | 306 MHz asked for, answered and read back (measured). 612 MHz under Linux on this board (measured) | **Measured at V1:** 408, 510 and 612 MHz are each offered exactly (`clock 41 round rate for 408 MHz: 408000000 Hz, exactly`, and the same for 510 and 612). Highest rate at the lowest voltage: 471.75 MHz (`clock 41 highest rate at the lowest voltage: 471750000 Hz`). **Still not known:** whether it refuses above some rate without Linux. "Round rate" asks and sets nothing; only the step itself shows it (V6, V7) |
| TPCs in use | One message to the power controller before the GPU's power is switched on: message 68, "set a strap", id 3, value 0xC (TPCs 2 and 3 off), which is what Linux's driver sends for this mode (source). No command to the GPU's PMU and no write of ours to a GPU register. Our driver starts all four today and refuses any other count; its buffers are already laid out for fewer (`falcons.rs`, `context_walk.rs`), but it never ran with fewer | The power controller applies the mask (source). How, we did not read | Two under Linux, four on the bare board at every start (measured). The mask does not outlast a restart (measured, see the sources table) | **Measured at V1:** the firmware knows message 68 (`message 68: known`). All four TPCs are on (`units in force, TPCs of GPC 0 off: mask 0x0, so 0 off`), and so is every FBP (`units in force, FBPs off: mask 0x0, so 0 off`), where Linux's file has the mask 2. **Still not known, as only sending it shows it:** whether the firmware takes message 68 from us, and whether the GPU then shows two TPCs. Whether our start of the GPU, written and tested for four, works with two: the first run with two is at 306 MHz, with the compared kernels of step 8, before any clock is raised |
| Memory | Message 83, "calculate and set", with a floor that gives 2133 MHz. The first plan's 21-byte message is this one. Unit, client number and figure are chosen after T0 and written down with their source before the code exists: Linux sends its floors in kB/s, a floor in kHz is allowed by the message and is what SLM-OS sends on an Orin Nano (source). "Set a highest rate" is not sent: mainline Linux never sends it, the message has no way to take a cap back except by naming a higher rate, and the power controller has never gone above 2133 MHz by itself on the bare board. Should it do so in a run, the run is recorded with the rate seen and is not "at the target". A rate set on clock 31 directly is not used: the code on develop may read clock 31 and never set it, and that stays | The power controller. It changes the memory's rate by itself today (measured: 204, 665.6, 2133 MHz) | The boot firmware's tables allow 2133 MHz on the bare board: the power controller went there by itself in case 2 on 2026-12-30, for 48 s, at 38.5 °C at most (measured). 24.83 GB/s there (measured). We never held it there through an answer | **Measured at V1:** the table has 4 rates, 204, 665.6, 2133 and 3199 MHz (`memory table: 2133000 kHz, a change to it takes 90000 ns`, and three lines like it). Command 2 exists (`message 83, command 2: known`), and so does command 3, which we do not send. **Settled from a source on 2027-01-01, not measured here:** client 2 (the CPU's cluster 0), unit kHz, figure 2133000; see "What V1 answered". **Measured at V3, 2027-01-01:** our firmware takes the request (`memory: asked for 2133000000 Hz: 2133000000 Hz`); the floor holds (`the last rate read while it was held: 2133000000 Hz, as in all 152 readings`); a floor of zero gives it up (`GIVEN BACK, seen at 204000000 Hz 1021 ms after the request`); the firmware then chooses by itself again, and the next cold start showed the rates of before |
| CPU | One register write for each working core: the number N for 1420.8 MHz, computed from the answer to message 67 (source), and written only if it is within the answer's lowest and highest and on a step that Linux would use. No message to the power controller sets it. Linux writes the same N for every online core of the cluster; we do the same for each core that S5 starts, before it computes | Hardware with the power controller's help, as the guide says (source); Linux's driver writes the register and nothing else. Not seen on our board: we cannot read the rail | 1420.8 MHz under Linux on this board, on all four cores (measured) | **Measured at V1:** the boot firmware left N = 155 in the working core, core 0 of cluster 0 (`CPU: rate register reads 0x9b, N = 155, which is 1984000 kHz`), which is the highest it allows; the counters agree within 0.6 % (`CPU: rate from its two counters: 1996712 kHz`). Message 67: `reference 38400000 Hz, input divider 3, post divider 1, N from 9 to 155, Linux's step 6`. So N for 1420.8 MHz is **111**, no longer an estimate (`CPU: N for 1420800 kHz would be 111: within the limits and on one of Linux's steps. Not written`). **Still not known:** the N of the other cores, which T0 does not read, and what happens to a core that is off when another core's register is written: nothing was written |
| Cores | Started by the firmware call that S5 uses; not part of this decision | | Linux had cores 0 to 3 on, one cluster, each at 1420.8 MHz (measured) | The rate a newly started core has before its register is written. V1 started no second core, so this stays (V9) |

**Read first (T0).** All of it asks and none of it changes anything: rate, state and "all info" of clocks 41, 304 and 31, and the state of clock 49; round rate of clock 41 for 408, 510 and 612 MHz; "highest rate at the lowest voltage" for clocks 41 and 31; the memory's table (message 31); whether commands 2 and 3 of message 83 exist; message 67 for cluster 0; the N register and the two counters of the working core; the over-current status (message 84); the cut-off temperature (thermal command 4); whether the firmware knows messages 68 and 83 (asked with message 23, which sends neither); in the GPU, once step 10 has started it as today, the two mask registers 0x820c38 and 0x820d38; the state of the I2C controller's reset and of its two pins, if a source for reading them is found. Thermal command 2, which sets a trip, and clock commands 2, 5, 7 and 8 are not among them. Each new message and number gets its row in `sources.md` before it is in the code, and `Request::is_permitted` in `kernel/src/tegra234/bpmp.rs` lets through exactly these.

**What V1 answered (2027-01-01, task 8.6).** The whole list of answers, with the log's checksum, is in `docs/benchmarks/granite-orin-speed.md`; the table above has each answer where it was missing. Set from them:

- **The CPU's number for 1420.8 MHz is 111.** The boot leaves 155, so T3 is a lowering, by 28 %. The code refuses a CPU that the boot left above the target (boot `t3-fast` in QEMU): T3 cannot run on this board before owner decision 12 is answered and the lowering is built.
- **T4's steps are 306, 408, 510 and 612 MHz.** That is decision 15's rule: the rates seen under Linux, and any between them that T0 showed to be given exactly. 510 MHz is now one of these. No image lists it yet; that is task 12.4.
- **The memory request is not set.** Known now: the message, its command 2, and that the table holds exactly 2133000 kHz. Not known: the client number. T0 has no question that returns one, and the sources name Linux's clients, not one for a kernel like ours. The unit and the figure depend on it, since only Linux's form (kB/s) has a sender we read. Until a source or the owner settles it, `Floor::CHOSEN` stays empty and no image can send the request.
- **The memory request, settled the same day from a source:** client 2, unit kHz, figure 2133000. SLM-OS, another bare-metal kernel on this chip (MIT, commit `7d639d1`, rows in `sources.md`, "Target stages"), sends the same message for client 2, which Linux names the CPU's cluster 0, and in kHz. It reports for an Orin Nano that the floor held through its whole boot. What is not the same: its board is a Nano and ours an NX, its firmware may be another version, and its floor was 3199 MHz. So at T2 three things are still assumed: that our firmware takes the request, that a floor of 2133 MHz holds, and that a floor of zero gives it up. Each is read back, the first two once a second for as long as the floor is held, the third by later readings (decision 15, "After the review of T2"), and another answer is a fall back or "not confirmed". Two facts from the same source: any such request makes the power controller compute the memory's rate anew, and after a floor is given up the rate falls in steps over some seconds (2133 MHz 1.3 s later, 204 MHz after 3.8 s). So "at rest" stays any rate up to 2133 MHz. `Floor::CHOSEN` holds this now. Which stages a kernel for the board holds is one list, `Image::BOARD`, and a build check in `arch/aarch64/src/rates.rs` names the same stages again. The owner agreed to the request on 2027-01-01 (owner decision 24). **V3 settled all three on 2027-01-01:** the request was taken, the floor held for 152 s, and it was given up within about a second.
- **What that client number may already stand for.** Linux's driver says in `tegra234_mc_icc_set` that MB2 and the power controller's firmware have set the bandwidths of all clients before Linux starts. So client 2 may hold a request of the boot firmware when our kernel begins. Ours replaces it, and the taking back sets it to nothing, not to what it was before. No question of T0 returns what it was. By the same sources it lasts until the power is cut and no longer.
- **Where T2's load comes from (built 2027-01-01, not run on the board):** the stage changes nothing until the GPU's step 9 has passed its case 1 in a boot with `10` in `\gpu\step.txt`. Then the launches of case 2 run as the load: 10 s at the memory's own rate, the floor, 10 s with it. Step 10 (the compared token, the timed answer, the second pass) and the 120 s watch run with the floor held, then it is taken back, before serial says DONE. The CPU's own answer comes before the floor, and its rate is that of today. A GPU step that fails is a wrong result to the stage: the floor goes back first, then the board switches itself off. On a fall back in step 9 or 10 the gate for work closes, so the board switches itself off as after any failure there. A kernel that hangs or panics takes nothing back; the floor is assumed to end with the power, as the power controller's memory does.
- **No target is out of reach by what the firmware offers.** So none is recorded as not reachable, and none is replaced by a higher rate.
- **Nothing in the sensor's way so far.** Both pins are set for the bus (`pin of the clock line: 0x1460, set for the bus: yes`; `pin of the data line: 0x460, set for the bus: yes`). Clock 49 is `not asked on by this side`, which does not say that it is off. The state of the controller's reset was not read: no source for reading it was found.
- **The firmware's own alarms are switched on without Linux.** Alarms 0, 1 and 2 answer `slows the chip: yes; fired 0 times`, the other 21 `no`. That these three are the guide's OC1 to OC3 is assumed from their number. At which current they fire is not known, so the plan still counts on none of them. The cut-off reads `105.0 C`.
- **One question was refused:** `clock 31 highest rate at the lowest voltage: refused, error -22`. Nothing in the plan needs that answer.

*Alternative:* raise to the 25 W mode's rates (8 cores, 1497.6 MHz, 408 MHz with four TPCs, 3200 MHz), which is NVIDIA's own budgeted mode, instead of the 15W mode's. Rejected as the target: Linux did not run there, so no reading of ours covers it, and it would not be like for like with the counted runs. Since the owner's answer of 2026-12-31 it is planned as the step after the target, once Linux has run there (decision 18).

*Alternative:* keep four TPCs at 306 MHz and call it equal, since units times clock are the same as two at 612 MHz. Kept only as the fallback of owner decision 9: it is not the same clock, and the table would have to say so.

### 14. Why this may go ahead before a meter exists, and where the evidence ends

`orin-ga10b-compute-v1` asks that above 408 MHz, or above UEFI's memory rate, the power of the same load is measured first, "with a meter at the supply, or with the module's sensors in L4T plus an allowance for the rest of the board". The second way now exists: L-power.

**What Linux's reading shows.** At exactly these three rates, with the GPU up to 100 % busy, the module drew 8.04 W at most. Its own input takes 25 W (5 A), and its firmware's alarm is at 25 W on average. That is a third of the limit. It stayed below 50 °C, with no throttle and no over-current event. It is one load on one day: 5 counted runs of about half a second each.

**What it does not show, because the bare board differs.**

| Difference | Which way it goes | What the plan does |
|---|---|---|
| Four TPCs on, where Linux had two | More power in the GPU at the same clock | No clock above 306 MHz with four TPCs in any target stage. T4 first starts the GPU with two, then raises the clock (owner decision 9). Four at 408 MHz come only in F2, after Linux was read with four at that clock (decision 18) |
| GPUSYS at 918 MHz on the bare board. Under Linux it was not read; the driver is written to keep it at GPC0's rate, which would be 612 MHz | More power in the GPU's shared part, if Linux had it lower | It ran at 918 MHz in every bare-board run so far, and T1 measures that. It is not changed here. Task 8.5 reads it under Linux; then owner decision 16 |
| FBPs: Linux's file switches one off in every mode. On the bare board none is off (measured at V1: `units in force, FBPs off: mask 0x0, so 0 off`) | Unknown. More units on is more power rather than less; how much was not measured | It differs from Linux's file, so the question goes to the owner with decision 9, as planned: point 9 of the owner's list. What the GPU shows under Linux is still to be read (task 8.5) |
| CPU: the working core runs at 1984 MHz on the bare board (measured at V1), above Linux's 1420.8 MHz and above the 25W mode's 1497.6 MHz. Found on 2027-01-01; this table did not foresee it | More power in that core. One core here, four online under Linux | L-power does not cover this rate. T1 measures the module with the core at it, before anything is raised. T2 and T4 would run beside a core at 1984 MHz, not at Linux's rate; T3 and T5 wait for owner decision 12 |
| Another load: our kernels are busy about 30 % of the time today, llama.cpp up to 100 % in each look under load. S1 to S6 will raise our share | Less today, more later | The sensor is read in every run at raised rates, not only in the T stages |
| Our working core never sleeps, and nothing switches unused parts of the chip off as Linux does | More idle power | T1 measures idle and both answers before any rate moves |
| Linux looked 2 or 3 times in a run, about 0.3 s apart, and each look is one sample of about a millisecond | A short peak may have been missed, under Linux and by us | Our limits leave room (decision 15). Our looks are the same kind of sample, four times a second: they are a watch on the level, not on peaks. The comparison is asked to look more often (decision 17) |
| No Linux: nothing slows the chip at 99 °C or switches it off at 104.5 °C | Less protection | Our own gate: no new work from 85 °C, stop at 95 °C, power off at 100 °C (`orin-thermal-fan-v1`). The firmware's own slowing at 103 °C and cut-off at 105 °C need no Linux (source), but the cut-off was never tried under our kernel |
| Fan: ours runs at full speed always. Linux's speed was not recorded | Cooler here: 37.8 °C against 49.7 °C (measured); the cause is assumed | Nothing |
| Over-current: the alarms at `VDD_IN` are the firmware's and the hardware's (source). Whether they are armed without Linux is not known; their limits may sit in the sensor, unset (inferred) | The slowing is switched on for alarms 0, 1 and 2 (measured at V1, `over-current alarm 0: slows the chip: yes; fired 0 times` and two like it). The current at which they fire: unknown | T0 asked (message 84); T1 reads the sensor's two limit registers. We do not count on them either way, and we do not write them |
| Voltage: Linux sets none of the core rails. The power controller has them (source), and for the CPU the hardware sets the voltage with the power controller's help when the rate register is written (source). Nothing we read ties either to Linux | The same as under Linux, as far as the sources say. Not seen on our board | We cannot read a core rail's voltage on the bare board. So every raise is to a rate Linux ran at, by the request Linux uses, with input current and temperature looked at before and after, and the answer compared: a rail that did not follow would most likely show as wrong results, which end the stage |
| The memory at 2133 MHz through a whole answer. On the bare board it was there once, for 48 s, by the firmware's own choice | More power in memory and its controller than in any of our answers so far | T2 is its own visit, before CPU and GPU are raised, and T1's figures stand beside it |
| The meter would also see carrier, fan and stick. The module's sensor does not | Nothing for the module; the supply's load stays unknown | The supply is rated 65 W by the owner's word. Module at 16 W at most (decision 15, since owner decision 23) plus 10 W for the rest (assumed, as in `llm-host-comparison-v1`) is 40 % of that (calculated) |

**What V2 measured (2027-01-01, task 9.5).** The record is in `docs/benchmarks/granite-orin-speed.md`. At today's rates the module draws about 6.6 W idle, 8.3 W at most in the CPU's answer, 10.6 W at most while the GPU answers, and in the minute of steady launches 10.79 W in the mean and **13.29 W, 2.632 A at most**. That is above L-power and above decision 15's 12 W and 2.4 A, with no rate raised by us: the power controller took the memory to 2133 MHz by itself. So the first two rows of this table, and the one on few looks, were right to expect more than Linux showed. The sensor's two limits for `VDD_IN` are at full scale (0x7ff8), so it holds no alarm for it. By the spec's "Measured load above the plan" no stage that raises a rate is run on this. Owner decision 23 was answered yes on the same day: 16 W and 3.2 A for T1 to T5. V2 stays not passed; no stage that raises a rate runs before boot B has been run again within the new limits and `t1` is recorded. **That has happened, later on the same day:** the repeated boot drew 10.65 W in the mean and 13.27 W, 2.632 A at most in 300 looks over 60 s, none failed. It is within the raised limits and would not have been within the old ones. T1 is recorded as passed on it and on boot A.

**So the answer is:** Linux's reading is enough to begin, and not enough to go without looking. It carries the plan as far as the same rates with the same number of GPU units, reached in steps, with the same sensor read on the bare board at every step. That sensor is what stands in for the meter, for the module's share. If it cannot be read on the bare board (T1), no clock is raised and the question goes back to the owner (decision 10 of the owner's list). Above the target the same reasoning is used once more and no further: a second reading under Linux, in the 25W mode, carries the plan to that mode's rates, units and cores (decision 18). Above those: meter first, and a decision by name.

**What stays a risk and is accepted by going ahead.** The fall back is software on the one working core. If the kernel hangs at a raised rate, nothing lowers it; the rate is one that Linux runs at for hours, the person cuts the power, and the firmware's heat cut-off stands behind (never tried under our kernel). The supply's own load is not measured at all before a meter.

**Nothing is permanent.** Every request is a message to the power controller, a write to the CPU's rate register, or a write to the I2C controller's own registers. None is stored where it outlasts a power cut. The strap message for the TPCs names registers that NVIDIA calls "fuse control": they stand in for the chip's fuse values until the GPU is restarted, and no fuse is burnt by them as far as the sources say; the measured sign is that the bare board has always shown four TPCs after Linux ran with two. Because of the word, the owner decides it by name (decision 9), and the first cold start after it must show four again. For the clocks: a cold start after step 10 has always shown 204 MHz and the 918 MHz preset again (measured). For the CPU's register that is assumed, and the first cold start after T3 checks it. No fuse, no firmware, no stored setting is touched.

### 15. One clock at a time, in steps, with a way back that needs nobody

**Order, from what can be undone most easily to what draws most:** T0 (reads only), T1 (reads the sensor), T2 (a state the firmware already chose by itself on this board), T3 (one core, one step, perhaps a lowering), T4 (first two TPCs at today's clock, which lowers the GPU's power; then the largest rise in power), T5 (all together, then cores). One stage for each boot, named in the stage file. A stage is offered only if the repository records that the one before it passed on the board.

**Steps.** T2 and T3 are one step each, as they are under Linux. T4 goes 306, 408, 612 MHz, which are the rates seen under Linux, and through any rate between them that T0 showed the power controller to give exactly. Before each step "round rate" is asked; if its answer is not the rate of the step, the step is not asked for, since a request that is rounded up would land above the step. After each step: 10 s of case 2's steady launches with the looks, then the next step. A compared pass and the timed answer run only at the last step reached. The person's wait after a burst, which the first plan had for every rate stage, is replaced here by the looks and the fall back; it stays for R5.

**Looks.** From T1 on, while any rate is above the boot's: `VDD_IN` voltage and current and the temperature at least four times a second, between launches, and each look printed once a second.

**Fall back by itself** (the rate before the stage is asked for again and read back, serial says why, the stage ends as not passed, and no further answer or launch runs in that boot: the fan stays at full speed and serial asks for a power cut) on any of:

| Sign | Value | Basis |
|---|---|---|
| Power or current at `VDD_IN` | above 16 W or 3.2 A in one look (12 W or 2.4 A until 2027-01-01) | Owner decision 23, for T1 to T5 only: 1.2 times the highest look of V2, 64 % of the module's 25 W and 5 A. Before: 1.5 times L-power |
| Rise against the step before, same load | more than 3 W | our margin: L-power's whole rise from idle to load was 3 W |
| Voltage at `VDD_IN` | below 4.75 V | Linux read 5.05 V; the firmware's own alarm is at about 4.5 V (source) |
| Temperature | 70 °C or more | our margin: 49.7 °C under Linux, 37.8 °C here. The gate's 85 °C stays above it |
| The sensor | two looks in a row fail | not seeing counts as a limit |
| Time | no look for 500 ms, which is two looks at four a second | as above. Since the second read a sign of its own: serial gives the gap, and does not blame the sensor |
| The power controller | refuses, or reports another rate than the one that "round rate" promised | a refusal is not asked again |
| The answer | a wrong token, or bits that differ in the compared pass | as in every stage. At a raised rate it may mean that a clock or a voltage is not right, so nothing more is run on it |

**Stop and call the person** (no new launch, fan at full speed, a line that says "cut the power"): 4.8 A or 25 W in one look, which is the limit `llm-host-comparison-v1` uses under Linux; 85 °C; or the request to fall back is itself not answered. Above that stand the kernel's power-off at 100 °C and the firmware's cut-off.

A stage that has ended, passed or not, is not started twice in one boot.

(Found while building T2 to T5 for the PC and QEMU, 2026-12-31. Three things were added to the rules above, each in the direction of asking for less. First, a stage acts only on what the same boot read: it asks T0's questions and reads the sensor as T1 does before it changes anything, and ends with nothing asked for if an answer does not permit it. Second, a fall back or a stop closes the kernel's gate for work, as a coming power-off does, so that the GPU's steps or an answer that had already begun end too; "no further answer or launch" would otherwise have held only for work that had not begun. This holds for T1's stop as well. For the GPU's steps it is the existing rule for a step that ends early: if the step had already changed the GPU, the board switches itself off. QEMU shows the gate closing before the GPU's steps and before an answer (boots `t2-work-gpu`, `t5-work`, `answer-work`); a fall back in the middle of a GPU step or of an answer is not among the boots. Third, one more look is taken right before the rates go back, so that work shorter than the time between two looks is looked at all the same. The strap is not taken back by the kernel: serial says after every boot that sent it that the next start must be a cold one without the stage line.)

(Found by three independent reviews of that code, 2026-12-31, and repaired the same day. Each again asks for less.

- **The strap and the GPU's power.** The code sent the strap "before this kernel asks for the GPU's power". The owner's yes says "before the GPU's power is on", and on the board the power controller has answered "on" for the GPU's domain at every start. Now the kernel asks for the domain's state before anything of T4 or T5 is changed and again right before the strap, and the strap goes only if the last answer was "off". **On the board as it starts today that means: the strap is not sent, T4 and T5 end with nothing changed, and V5 to V8 cannot run as planned.** That is owner decision 22. The answer itself is weak evidence either way: the message's definition says it is what was last asked for and "may not reflect the physical state" (source).
- **The strap and the GPU's step 2.** A boot whose `\gpu\step.txt` does not permit step 2 cannot read the GPU's mask, so the strap is not sent in it.
- **The record is kept for each line,** not for each stage: `t4` (two units at 306 MHz) must be recorded before `t4 408` is offered, that before `t4 612`, and that before `t5`. Before, `t4 612` was offered as soon as T3 was recorded.
- **A step follows only a load that was seen.** A look that failed counts as unknown, not as within the limits: the next step is asked for only if every look of the 10 seconds before it showed power and temperature, and there was at least one. Two failed looks in a row still fall back, as before.
- **"The sensor was read" means a reading.** Before anything is raised the first look must show power and temperature within the limits, and the sensor's configuration must be the one after power on, in which every look is a new measurement. The sensor keeps its configuration over a warm restart, and the register that would say "new value ready" is the one we never read.
- **The CPU.** The limits are asked for cluster 0, so nothing is computed or written for a working core of another cluster. After a write the kernel waits 0.9 ms, three times what Linux allows the cluster (source), before it believes the two counters; without that a good rate could be taken for a wrong one and T3 would fall back for nothing.
- **The sensor's bus.** The first word of a packet is now the one Linux sends on this board (with its controller number, 0xF); after a message that failed on the bus the controller is set up again, as Linux does (its reset was left out; done since the second read, below); and the bus is refused above 360 kHz instead of 400 kHz, because the timings written are the standard mode's.

Not repaired, and left as it is: the looks during the boot's work come only when that work lets them (an answer or a GPU step that hangs with a rate raised is not looked at; the run is attended); "the memory is back" is any rate up to 2133 MHz, with the rate seen printed beside it; nothing enforces the cold start after a strap.)

(Second read before the first visits, 2026-12-31. Two further independent readers took the state `e100816`: one compared T0 and T1 with the sources and with the machine code of the board's image, the other read the repairs above and ran the image against hostile files and failures. **Neither found a way in which T0 or T1 can damage the board or change anything that outlasts a power cut, nor a way from the stage file to a strap, a clock rate, a memory floor or a CPU register in a board's kernel.** Each finding was checked again in the code and the sources before it was repaired:

| Finding | Verdict | What was done |
|---|---|---|
| A "done" that comes late is taken for the next message's, and the sensor can stay "unknown" for the whole boot | True; shown on the PC | The status is cleared before each packet; after a failed message, and after one without data, the kernel waits two bit times, resets the controller and sets it up. Tests in `i2c.rs`, boots `t1-…` |
| A bus error (SError) is masked in this kernel and was not told | True | The CPU's pending bit is looked at after each access of the two stages; the stage ends and says so. Boots `t0-bus-error`, `t0-bus-before`, `t1-bus-error`, `t1-bus-looks`. An error that the firmware takes itself is still not seen |
| The controller's interrupt was assumed off | True, and harmless either way, say both readers | Number 58 is switched off before the set-up |
| A USB-C controller sits on the sensor's bus | True | In the sources table; task 8.5 lists the bus under Linux |
| Wrong words on serial: the bus limit, flag bit 30, and what happens to the board at a stop | True | Corrected; boot `stage-stop` shows the stop during a GPU step |
| Cited lines and one release name in `sources.md` | True | Corrected there |
| An older answer "off" for the GPU's power outlived a question that got no answer | True; one of two locks, for T4 and T5 only | It is forgotten before each question; test `the_strap_is_not_sent_while_the_gpus_power_reads_on_or_was_not_read` |
| The code of T2 to T5 is in the board's image, though nothing can start it | True | It is left out of an image that holds no such stage, and the build fails if a made-up memory floor gets in |
| No boot lets the sensor die during work | True | Boot `stage-dies`: same tokens from the GPU. The stand-in's clock is now the real counter |
| One long gap is told as a failed sensor | True. The edge is 500 ms, not 400 ms as the reader wrote | The sign "no look came in time", with the gap |
| A sensor not set up as after power on is printed without a warning | True | A NOTE line; boots `t1-config`, `t2-config` |
| A board's kernel refuses `t1` | True, and meant so | Nothing: `RECORDED` gets `t0` when V1 is recorded (task 8.4), and V2 needs a new image |

The limits at the module's input and the heat were compared with NVIDIA's guide for r36.4 on the same day: 25 W on average and 30 W for a moment at `VDD_IN`, slowing at 99.0 °C. Our stop at 25 W and 85 °C lies at or under each. The guide gives no figure in amperes; 4.8 A rests on the 5 A of the sources table. The figures quoted from `nvpmodel` are those of the file `nvpmodel_p3767_0000.conf` in NVIDIA's package 36.4.7.

**Open after it:** the repairs in this table have not been read by another reader, and the module that touches the board's real registers runs for the first time at V1.)

(Third read, of the repairs above, before V1; repaired on 2027-01-01, before V2. That reader said GO for V1, which has passed since. Their findings for V2:

| Finding | What was done |
|---|---|
| A sensor that stays silent is asked for the whole boot, and each failed look costs a reset of the bus controller | After 10 failed looks in a row serial says that the sensor is not read again in this boot, with the number of resets, and no look follows. This is for a boot in which no rate is raised; with one raised, two failed looks fall back as before. Beside an answer serial now gives the number of resets too. Host test `ten_failed_looks_in_a_row_and_no_fewer_give_the_sensor_up`, boots `t1-silent`, `stage-dies` |
| Clock 49 was switched on only if the firmware's answer was not "on", and that answer is only what was asked for earlier | The request is always sent. It is the same one request as before, so nothing new can be asked for. V1's answer was "not asked on by this side", so V2 would have sent it anyway. Boots `t1` and `board-t1`, word for word, fail without the repair; `t1-clock-off` is our board's own case and passes with and without it |
| After a bus error in T0 or T1 the boot went on to the answer and the GPU | No answer and no GPU step runs in that boot any more; the gate for work closes as at a stop. Boots `t0-bus-gpu`, `t1-bus-pins-gpu`, `t1-bus-gpu`, `t1-bus-looks`, `answer-bus` |
| Linux also clears the bus after it was lost, and our kernel does not | Written down in `sources.md`, "The pins and the I2C controller". Not built: the result is "unknown", and nothing is raised |

The first three each have a boot that fails without the repair; that was tried by taking each one out. No other reader had read these repairs at that time.)

(Fourth read, of these repairs and of the record of V1, at `ad645aa`, 2027-01-01. Two readers, one for safety and one for the record: **both GO for V2**, if V2 gets a sheet of its own that names its own image, and if the boots are attended. The kernel for the board was not changed after it: only QEMU's stand-ins, the tests and the documents were. Their findings:

| Finding | What was done |
|---|---|
| V2's boot B (`t1` with step 9 and case 2) is in no test | Boots `stage-minute`, `stage-minute-dies`, `stage-minute-stop` |
| No boot shows clock 49 refused, or its request not answered | Boots `t1-clock-refused`, `t1-clock-silent`: the stage ends, without the reset and without a touch of the controller |
| No boot shows that work already under way ends at a bus error that comes later | Boots `t1-bus-work-gpu` (the GPU's power is then not asked for), `answer-bus-work` (in the middle of the answer), `stage-bus` (in step 9: the board switches itself off) |
| At every poll of `t1` a pending bus error is looked for, also during a GPU step. If the step caused it, serial names the sensor's stage all the same; and once the sensor is given up, nobody looks any more | True. The result is safe. Left as it is before V2, so that the image on the board is the one that was read; it is an open point of task 9.4. Until then the last line that begins with `>>` says what was being done |
| Three ends of `t1` are safe and easy to misread | Explained in `docs/jetson-orin-uefi-boot.md` and on V2's sheet |
| Five wrong words in the record of V1, and a wrong boot named in the table above | Corrected |)

The limits are a pure function of the looks and the time, as the temperature monitor's are, so every edge is tested on the PC. The figures are a proposal: owner decision 11. Readings may lower them, not raise them. (That sentence was set aside once, by name, for power and current: owner decision 23 of 2027-01-01. It holds again for the new figures.)

(V2, 2027-01-01: the sensor answers, at a bus of 100 kHz from a clock of 136 MHz. Boot A kept every limit. Boot B did not: seven looks on serial above 12 W and 2.4 A, 13.29 W at most. V2 has therefore not passed, `RECORDED` does not get `t1`, and the two figures go back to the owner: point 23. Found with it: in a boot that raises nothing the kernel tells each sign of the table only once, and where power and current are both above it names the power only. So serial does not say how often the table was left. The kernel should tell each leaving of the table and each return, and after the minute the looks, the failed ones, the longest gap, the mean, the highest, and how many looks were above each limit: task 9.7.)

(After V2, 2027-01-01, for boot B again. Built on the PC, read by an independent reader (GO), and run on the board the same day: see the end of this block.

- **The two figures.** 16 W and 3.2 A stand in `Limits::TARGET` (`kernel/src/tegra234/power.rs`). Only `Stage::limits` hands them out, and only to T1 to T5; for T0 and F1 to F5 it has none, so no later stage can run on them by mistake. The F stages get theirs from `Limits::full`, which takes nothing from `TARGET` but the voltage and the temperature. The stop is as it was: 25 W, 4.8 A, 85 °C.
- **What serial tells of the table** in a boot that raises nothing. Each leaving, with every limit that the look passed; a limit that comes on top while the looks are outside, if it is new in this boot; and the return, with how many looks were outside and all that was passed meanwhile. A look that shows no power or no temperature is no return.
- **The bound.** The first 20 leavings of a boot are told, each with its return. Then one line says that from here on they are counted, and told only for a limit that was not passed before in this boot. So there are 55 lines at most, whatever the looks show, and no limit is passed without a word. Serial says both the limits and this bound when the looks begin. The `power:` line beside an answer and the line after the minute give the number of leavings.
- **After the minute of case 2** one line: looks, time, looks a second, failed looks, longest gap, mean and highest `VDD_IN`, and how many looks were above 16 W, above 3.2 A, below 4.75 V, and at 70 °C or more. Failed looks are counted on serial only in this line and in the `power:` line beside an answer. In step 9, a single failed look between those two or after the minute is seen only if it falls on one of the lines told once a second, as `unknown`; two in a row are told as a leaving of the table.
- **The minute is 60 s.** In both runs on the board it ended after 120,000 launches, which was our own upper limit on the count: 48.0 s on 2026-12-30 and 46.2 s at V2. With the memory at 2133 MHz, which the power controller chooses by itself, a launch takes 385 us in the mean, so 60 s are about 156,000 launches. The upper limit is now 240,000. The minute ends with the first launch after 60 s; the limit of 90 s for the whole of step 9 stays, and at V2 the minute began within a second of that step (by the heartbeats). Nothing else of a launch changes: places and ring go round as before, and a launch's number has 32 bits. This replaces the 120,000 in the design of `orin-ga10b-compute-v1`. It is the same load for 14 s longer: the chip went from 39.2 to 41.1 °C in V2's 46 s.
- **Found with it, and repaired:** (1) a look above a limit did not end a row of failed looks, so two failed looks with such a look between them counted as two in a row. (2) The PMU has to be looked after every 100 ms, and serial takes 87 us for each character. The new line after the minute with the two that follow it would have come close to that, and the lines after each part of case 1 already did. Now somebody looks after the PMU between them; a host test adds up the lines between two such looks and allows 60 ms, which leaves 40 for a heartbeat and a look at the sensor.
- **Run on the board on 2027-01-01** (image of `f413d3f`): 156,534 launches in 60,022 ms, 300 looks, 4.9 a second, none failed, the longest gap 200 ms, 13.265 W and 2.632 A at most, the table left 0 times, 156,575 of 156,575 products with equal bits, 37.8 °C at most. It met every rule of its sheet. So `RECORDED` gets `t1`. That morning's boot B missed the limits it ran under, and stays not passed; the limits were raised after it, by owner decision 23. Six of the 60 lines told once a second were above the old 12 W and 2.4 A.)

*Alternative:* no fall back, only the person at the power. Rejected: a person reads serial slower than four times a second.

**After the review of T2 (2027-01-01, task 10.3).** An independent reader said NO-GO for the code at `0fce3b9` and found nothing that can damage the board or outlast a power cut. Every finding was checked in the code and is right. What changed:

- **"Given back" needs a later reading.** One reading right after the request shows nothing: by the source the rate takes seconds to fall, and a floor that the firmware kept would read the same. At the stage's normal end the memory's rate is now read once a second for up to ten seconds, with looks, from one second after the request on. The first reading below 2133 MHz is told as "GIVEN BACK" with its time. If none comes, serial says "NOT CONFIRMED" and the stage has not passed. After a fall back or a stop nobody waits: serial always says "NOT CONFIRMED", and the plug ends it. One limit stays: if the power controller holds 2133 MHz by its own choice for ten seconds without load, a floor that was given up is told as not confirmed. In V2's 120 s watch it read 204 MHz at the first reading, about ten seconds after the minute.
- **The held rate is read once a second**, beside the told look, at the end of each load and at the last look. Any other rate than 2133 MHz, higher or lower, and no answer, is a fall back. Each `held` line gives the rate read at the end of its load and not the rate asked for; a load before the floor that ended above 2133 MHz ends the stage with nothing asked for.
- **A bus error or a lost sensor ends the stage before the floor, too.** After each look: a bus error pending, or ten looks failed, closes the gate for work, so no further step of the GPU runs.
- **The image names its stages.** `Image::BOARD` and the build check must name the same stages, in the same order, without a list of rates. What writes the CPU's register, the strap and the GPU's clock depends on T3, T4 and T5 by name, so an image with T2 holds none of it.
- **The temperature is asked for at every look of a stage**, about five times a second, instead of taking the monitor's reading, which comes once a second.
- **For T4, before V5:** GPU steps that failed no longer have the GPU's clock raised after them. No boot in QEMU shows it: the one way to get there is a failure between the units' reading and the end of step 2, and the stand-in has none.

**Open points, written down and not repaired:**

- *A launch that hangs* is waited for up to one second, and in that time nobody looks at the module's power, so the four looks a second of the spec are not kept in that one case. The temperature monitor goes on. The launch's error then gives the floor back at once. To look at the sensor from inside that wait is possible and would put a slow bus into the GPU driver's innermost loop; it is left to the owner and the reviewer whether V3 needs it.
- *A limit passed in the ten seconds before the floor* also sends the taking back, though no floor was asked for. The spec asks for the rate before after every limit. By the sources it sets a request of client 2 to nothing. So serial may show that message in a boot that never held the memory.
- *In T5* the looks belong to the rate raised last, so the memory's rate is read once a second only until the CPU is raised. To be settled before V8.

### 16. What is built and tested without the board, and what is a visit

**On the PC and in QEMU.** QEMU's stand-in for the power controller (`arch/aarch64/src/thermal_probe.rs`) already answers ping, temperature and one clock. (Found while building it, 2026-12-31: that file stands in only for UEFI's own protocol before the handover. The stand-in that the kernel's client talks to afterwards is `arch/aarch64/src/cooling_test.rs`, with `gpu_test.rs` beside it, and that is the one that was extended: `rates_test.rs`.) It gets: set and round rate for clock 41 with a list of offered rates; the memory's table and message 83, with a firmware that knows command 2 and one that does not; message 67 and a made-up page for the CPU's registers; messages 84 and thermal command 4; message 68, with a firmware that takes it and one that answers "not permitted"; an INA3221 behind a made-up I2C controller. With these, tests show: every request word for word against its row in `sources.md`; that no rate above the target can be sent, by any line of the stage file (612 MHz for clock 41, 2133 MHz for the memory, the one N for the CPU, 4 cores); that a rounding answer above the step stops the step; that only id 3 with value 0xC can be sent as a strap, and only before the GPU's power is switched on; that no clock above 306 MHz is asked for while the GPU shows four TPCs; that register 0x0F of the sensor is never read and no register of it written; each row of the fall-back table, at its edge, with the old rate asked for again; a power controller that refuses, answers late, or reports another rate; a fall back that is not answered; two stages named at once; a stage whose predecessor is not recorded. For the full-performance stages the same tests run with the second list (408 MHz for clock 41 with four TPCs, the one N for L25-cpu, the memory's rate of F0, 8 cores) and the limits of decision 19, and show in addition: that no F line is taken while the repository's record of F0 is missing or shows a look above its limit; that 408 MHz with four TPCs and 612 MHz with two can each be sent and no other pair above 306 MHz; that no strap is sent in a boot with an F line; that 918 MHz and 1173 MHz, and any N above the one for L25-cpu, cannot be encoded. None of this shows what the real firmware answers. That is T0.

**Visits.** Each is attended, begins from a cold start, and ends with a power cut. "Ends early" always means: the kernel has fallen back or stopped, serial says why, and the person cuts the power.

| Visit | Stage | The owner sees on serial | Ends when | Ends early when |
|---|---|---|---|---|
| V1 | T0 | A block of lines: rates, tables, the CPU's number and measured rate, alarms, cut-off, the GPU's masks. Step 10 as today after it | The block and step 10's answer are printed | Never by a limit: nothing is changed. A message the firmware does not know is printed as such |
| V2 | T1 | The sensor's configuration and limits once; then `VDD_IN` in volts, amperes and watts once a second: idle, the CPU's answer, the GPU's answer, 60 s of case 2 | Case 2 is over | The sensor does not answer, or its pins are not set: the stage says so, changes nothing more, and no later stage is offered |
| V3 | T2 | The memory's rate asked for and seen, 10 s of load with looks, compared pass, timed answer, the floor taken back, the rate after it | The rates after taking back are printed | A row of decision 15 |
| V4 | T3 | The CPU's rate before, the number written, the rate measured after, looks, the CPU's answer and the GPU's answer | The old number is written back and the rate printed | as V3 |
| V5 | T4, two TPCs at 306 MHz | The state of the GPU's power domain, the strap's answer, the GPU's mask (two TPCs), step 8's compared kernels, then the compared pass and the timed answer, all at 306 MHz, with looks | The timed answer is printed | The GPU's power domain does not read "off" (as at every start so far): the strap is not sent, nothing is changed, and the GPU starts with four units as without the line; owner decision 22 must be answered before this visit is worth making. The strap is refused, or the GPU does not show two TPCs: the GPU is not started in that boot. A wrong result: as V3 |
| V6 | T4, 408 MHz, two TPCs | Round rate's answers, the step, 10 s of load with looks, compared pass, timed answer, 306 MHz again | 306 MHz is read back | as V3 |
| V7 | T4, to 612 MHz, two TPCs | as V6, step by step | as V6 | as V3 |
| V8 | T5 | All three rates at the target, the recorded question, 3 boots | The third boot's answer | as V3 |
| V9 | T5, cores | The CPU-alone answer on 2, 3 and 4 cores, one more for each boot, each core's rate set before it computes | The fourth core's answer | as V3 |
| V10 | F0, under Linux, 25W mode | On the board's own screen or over its network, not on our serial line: the mode before, the switch, the comparison's counted run on the GPU and the CPU-alone run with 8 threads, each with its looks; the switch back, and `check` | `check` shows the mode and limits of the first look | The comparison's script stops a host at 25 W for 5 s, 4.8 A or 85 °C; then the mode is switched back and the visit is over |
| V11 | F1 | As V4, with the number for L25-cpu | as V4 | A row of decision 19 |
| V12 | F2, four TPCs at 408 MHz | The GPU's mask (four TPCs, no strap sent), round rate's answer, the step, 10 s of load with looks, step 8's compared kernels, compared pass, timed answer, 306 MHz again | 306 MHz is read back | as V11 |
| V13 | F3, if L25-memory is above 2133 MHz | As V3, with the rate of F0; then a ping of the power controller | The rates after taking back are printed and the power controller has answered | as V11 |
| V14 | F4 | All three at the full-performance target, four TPCs, one working core, the recorded question, 3 boots | The third boot's answer | as V11 |
| V15 | F5, cores | The CPU-alone answer on 5, 6, 7 and 8 cores, one more for each boot, each core's rate set before it computes | The eighth core's answer | as V11 |

After V3, V4, V5, V7 and V8 the next cold start, without a stage line, must show the rates and the four TPCs of V1. V6 and V7 may be one visit if V6 passed and the owner is still there; each is still its own cold start. If owner decision 9 is answered otherwise, or the strap is refused, V6 and V7 are not run: the GPU stays at 306 MHz with four TPCs, and T5 says so. A visit under Linux, at a time when `llm-host-comparison-v1` has the board there anyway, reads what only Linux can show (task 8.5); it changes nothing on the board.

**What must be true before each visit for full performance.** Each is attended, like V1 to V9. After V11 to V14 the next cold start, without a stage line, must show the rates and the four TPCs of V1.

| Visit | Before it |
|---|---|
| V10 | Owner decisions 17 and 18 answered. The comparison's script can run its setting A and looks at least 10 times a second (that change's tasks). The mode found is noted. V10 changes Linux's power mode for the visit and nothing else, and needs none of V1 to V9: it may be taken at any visit under Linux, and the earlier the better, since everything after it rests on its reading |
| V11 | V10 recorded, with every look at or below 20 W, no over-current count and no throttling under Linux; if not, no F stage is offered and the question goes back to the owner. V2 (the sensor) and V4 (T3) passed, V8 recorded. Owner decision 19 answered. The number for L25-cpu lies within the firmware's range and on Linux's steps (T0) |
| V12 | V11's conditions on V10, V2 and owner decision 19. V8 recorded; the cold start after it showed four TPCs. T0 showed that the power controller gives exactly 408 MHz. L25-units is four and L25-gpu is 408 MHz. If T4 never ran, because the strap was refused, this is the first visit that raises the GPU's clock, and it then begins with 10 s of case 2 at 306 MHz with looks |
| V13 | V10 saw the memory above 2133 MHz under load, and T0's table holds that rate. V3 (T2) passed. Owner decision 20 answered yes |
| V14 | V11 and V12 passed, and V13 passed or recorded as not run with its reason. The highest looks of V11 to V13, added as rises above V8's, stay below decision 19's fall-back value (calculated before the visit and written on its sheet) |
| V15 | V9 (four cores) and V11 passed. V10's CPU-alone run on 8 cores recorded within the limits. The GPU's channel idle |

When a meter exists, P0 is run at the next visit, whatever stage that is, and the meter is then read at every later one. R5 has no visit planned.

### 17. Note for `llm-host-comparison-v1`: a setting where SmallAIOS is raised

That change is on another branch with work in flight, so it is not edited here. It needs, by its own update:

- **A fourth setting in its design decision 6,** here called C: Linux as found in its 15W mode (its setting 0, unchanged), SmallAIOS at T5's rates. It answers "which software does more with the same chip" from the other side than B does, and without changing Linux.
- **Its 5 % rule applied to C:** a table of C is "at equal clocks" only if the recorded GPU, memory and CPU rates of both sides lie within 5 % of each other. Beside the rates it must show the TPCs in use on each side, and say "not equal units" if they differ.
- **Its spec requirement on settings** (the one that keeps the 25 W mode's results apart from those "near the rates that SmallAIOS had") gets C as a third kind of result, kept apart from both.
- **Tasks to add there:** (a) `serial` reads our new lines: who set each rate, the rates seen, the TPCs in use, `VDD_IN`; (b) a board task for C: 3 boots on the GPU path and 3 on the CPU path at T5, tables named by the 5 % rule; (c) `check` and `run` record the TPC mask, the FBP mask, the rate of GPUSYS beside that of GPC0, the fan's speed and the cores online in the table heads, and `run` looks at least 10 times a second, so that a peak of the current is less likely missed; (d) its page's first table, which says "not at equal clocks", gets C's table beside it; (e) its design decision 7 says that the module's sensor "has no counterpart on our side": with T1 it has one, so energy for each token can be given for both sides at `VDD_IN`, named as the module's share; (f) its `check`, with root rights and reading only, records under Linux what T0 reads on the bare board: the CPU's list of rates, the memory's table, the GPU's list of rates, channels 2 and 3 of the sensor, its configuration and its limit registers.
- **Setting B** (Linux held down to our rates) stays possible. Whether it is still wanted is owner decision 14.
- **A fifth setting, here called D, for full performance:** Linux in its 25W mode (its setting A, which it already plans), SmallAIOS at F4's rates, and for the CPU alone at F5's. The 5 % rule and the units apply as for C; the table also gives the cores on each side, since Linux has 8 online and we keep one beside the GPU. Tasks to add there beyond (a) to (f): (g) the run of setting A is made early, as our F0: the mode noted before, `sudo nvpmodel -m 3`, the counted run on the GPU, a counted run with no layer on the GPU and 8 threads, `sudo nvpmodel -m 2`, `check` after; with the looks of (c), the over-current counters and the throttle signs before and after, and the memory's rate at every look; (h) a board task for D: 3 boots on the GPU path at F4 and 3 on the CPU path at F5. Its page already says that setting A "is not Linux's best on this chip" and that MAXN "is not run because it has no power budget"; D's table repeats that for both sides.

### 18. Full performance means the highest mode with a power budget, and no more

The owner wants SmallAIOS taken on "to the full performance within safe power limits", to compare that too. There is no meter for the 19 V side yet. So this decision settles what "safe" can rest on without one.

**Which limits are whose, and who can see them.**

| Limit | Whose | Source | Seen on the bare board by |
|---|---|---|---|
| 25 W on average and 30 W for a moment at `VDD_IN`; 25 W is the module's "TDP budget" | The module's, NVIDIA's | the guide (sources table) | The module's own sensor, channel 1: it measures exactly this input |
| 5 A at the module's input | The module's | NVIDIA's staff answer (sources table) | The same channel |
| About 4.5 V under-voltage at `VDD_IN` | The module's | the guide | The same channel's bus voltage |
| Chip temperature: slowed at 99 and 103 °C, cut off at 104.5 and 105 °C | The module's | the guide | The power controller's temperature zones, which the kernel reads today |
| The CPU/GPU rail and the SoC rail | The module's | No limit for them was found in the guide | Channels 2 and 3 of the sensor: recorded, judged by no limit |
| What the carrier's converter from 19 V to 5 V can give, and what it loses | The carrier's | Not looked up; the carrier is sold with this module, whose budget is 25 W. An open question | Nothing on the board. A meter beside the sensor |
| Fan and stick | The carrier's side | not measured | A meter beside the sensor |
| 65 W | The supply's, rated, by the owner's word | its label, 19 V 3.43 A | A meter |

So every limit that protects the chip and the module is a limit at a place the module's own sensor or the temperature zones read. The meter reads none of them better; it reads the rest of the board and the supply.

**Which mode.** The board's Linux lists MAXN, 10W, 15W and 25W (measured, from its own file). NVIDIA's table for this module gives a power budget for three of them and "n/a" for MAXN, and says of MAXN that it is "an unconstrained power mode", in which "hardware throttling is engaged when the total module power exceeds the TDP budget", and an experimental mode for making custom modes (sources table). So the highest mode that NVIDIA supports with a stated budget is the **25W mode**, and its budget equals the module's 25 W. MAXN is listed and may be chosen, but NVIDIA states no budget for it: what holds the module within its limits there is the hardware slowing, and we do not know that it is armed without Linux.

**The proposal: full performance is the 25W mode, as Linux is measured in it on this board.**

| | 25W mode, from the board's file | The target (15W mode, measured) | MAXN, for comparison; not planned |
|---|---|---|---|
| GPU core clock | 408 MHz at most | 612 MHz | 918 MHz |
| GPU units | 4 TPCs | 2 | 4 |
| CPU | 1497.6 MHz at most | 1420.8 MHz | 1984 MHz |
| Cores online | 8 | 4 | 8 |
| Memory | no limit in the file; 3199 or 3200 MHz in NVIDIA's table | 2133 MHz seen | 3199 or 3200 MHz |

"Safe" then means four things together, and each can be checked without a meter:

1. No rate, number of units or number of cores above this mode's. NVIDIA budgets this set at the module's own 25 W.
2. Only after Linux was read in this mode on this board with the same model and question (F0), and only up to the rates Linux was seen at there. If that reading shows a look above 20 W, an over-current count or throttling, no F stage is offered.
3. Reached one clock at a time, each in its own attended boot, with the module's sensor looked at four times a second and the fall back and stop of decision 19, which lie at or below the module's documented limits.
4. Nothing that outlasts a power cut, as before.

**Said plainly, so that nobody expects more than this gives.** In this mode the GPU's clock is lower than at the target: 408 MHz with four units against 612 MHz with two. Units times clock is a third more (calculated); what our kernels gain is unknown, and for kernels that wait for memory it may be nothing. The memory at 3199 MHz and eight cores for the CPU-alone answer may gain more. The most this chip can do is MAXN, and the comparison's page says the same of Linux. That is R5, kept apart, because NVIDIA gives it no budget.

**What the 19 V meter is still needed for, and what its absence blocks.**

- The carrier's share: its converter's loss, the fan, the stick. Without a meter it is assumed, 10 W as in `llm-host-comparison-v1`.
- The supply's margin, measured and not calculated. Calculated: our fall back at 20 W at the module plus the assumed 10 W is 30 W, below the 35 W rule of `orin-ga10b-compute-v1` and less than half of the rated 65 W. Even the module's documented 30 W for a moment with twice the assumed rest is 50 W, still below the rating. So the supply is not what limits these stages, as far as a label and an assumption can say.
- Energy for the whole board in the comparison's tables, and closing `orin-ga10b-compute-v1`'s power plan for the whole board.
- R5. There the module may come near its own 25 W, the calculated figure at the supply reaches the 35 W rule, and a calculation is no longer enough.

Its absence blocks R5 and every figure about the whole board, and nothing else. It does not block F0 to F5: they are bounded where the module's limits are, and the sensor that reads there is the module's own. If the sensor cannot be read on the bare board, nothing is raised at all (owner decision 10), with or without a meter. A meter stays recommended (owner decision 1): it turns two assumptions into measurements.

*Alternative:* take MAXN as "full performance", since Linux offers it. Not recommended now: no budget from NVIDIA, the protection it relies on is not known to work on the bare board, and the comparison's script refuses to run Linux in MAXN, so no reading of ours would cover it. It is owner decision 21, to be asked again after F4 with figures.

*Alternative:* four TPCs at 612 MHz, between the two modes. Rejected: none of NVIDIA's modes with a budget runs it, so no reading under Linux can cover it short of MAXN.

*Alternative:* wait for a meter, as the first plan did. Rejected for the F stages by the table above; kept for R5.

### 19. Limits and steps of the full-performance stages

The rules of decision 15 hold as they are: one stage for each boot, named in the stage file; offered only if the stage before is recorded; "round rate" before a step; 10 s of steady load with looks after it; the looks four times a second; the fall back that needs nobody, after which no further answer or launch runs in that boot. Each F stage is one step: F1 from the target's N to the next of Linux's steps, F2 from 306 to 408 MHz, F3 from 2133 MHz to the rate of F0. Only the figures of the fall back change, since the load is meant to be higher:

| Sign | Target stages (decision 15) | F stages | Basis |
|---|---|---|---|
| Power or current at `VDD_IN`, one look | 16 W or 3.2 A (owner decision 23; these do not pass on to the F stages) | The lower of 20 W or 4.0 A, and 1.5 times the highest look of F0 for the same kind of run (the GPU run for F1 to F4, the CPU-alone run for F5) | 1.5 times Linux's reading, as before. 20 W is four fifths of the module's 25 W average limit: we fall back before the hardware would slow the chip, and do not count on the hardware |
| Rise against the stage before, same load | 3 W | F0's rise from idle to load, and 5 W at most | As before: the whole rise that Linux showed. 5 W is our cap, a quarter of 20 W |
| Voltage at `VDD_IN` | below 4.75 V | the same | The module's limit does not move with the stage |
| Temperature | 70 °C | the same | Our fan runs at full speed. If F0 shows more than 70 °C under Linux, that is recorded and the limit stays |
| The sensor, the power controller, the answer | as decision 15 | the same | |

**Stop and call the person:** 25 W or 4.8 A in one look, 85 °C, or a fall back that is not answered. These are not raised for the higher stages: they are the module's own average limit and its input current, not margins of ours. A stage that needs more than that is not a stage of this plan.

The figures become fixed numbers when F0 is recorded (task 14.3), and are written here with the reading they come from. Readings may lower them, not raise them. They are a proposal: owner decision 19.

Why a single look above 20 W ends a stage although NVIDIA's 25 W is an average: a look is one sample of about a millisecond, so it may be a peak. Ending on it errs on the safe side and costs a repeat of the visit at most.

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

For such models the cost of a launch would matter little, and the memory rate and the bytes for each weight would decide. That is why T2 and F3 are in this plan although they gain little for the 350M.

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

**Decided, 2026-12-31, point 9:** asked "May SmallAIOS send that one message to the power firmware to switch off two of the GPU's four units, tried first at 306 MHz?", the owner answered "yes you can send two fo fhte 4 units but would liek to get to the full performance within safe power limits to compare." The yes has the limits of the question and of the plan it was asked about, and no others are read into it:

- one message to the power controller, message 68, "set a strap", with one id (3, the TPCs of GPC 0) and one value (0xC, TPCs 2 and 3 off), which are the ones Linux sends in its 15W mode;
- only before the GPU's power is switched on, and at most once in a boot. (The code holds this to the letter since the review of 2026-12-31: the strap goes only if the power controller's last answer for the GPU's power domain in that boot was "off". On the board that answer has been "on" at every start: point 22.);
- first at 306 MHz, with every result compared (V5), before any clock is raised with two units;
- the cold start after it, without a stage line, must show four units again. If it does not, nothing further runs and the owner is told at once;
- if the firmware refuses the message or does not know it, or the GPU does not show two units, the GPU is not started in that boot, the message is not sent again in another form, and the question comes back;
- no other id, no other value, no write of ours to a GPU register for it, no fuse, nothing stored.

The answer came before tasks 8.4 and 12.1 had put the firmware's own answers and the checked source rows in front of the owner. Should either show something that speaks against the message (most of all anything that suggests the setting outlasts a restart), the question goes back to the owner before V5 (task 12.2).

(V1, 2027-01-01, task 8.4: the firmware knows message 68. The GPU shows four TPCs, after Linux had run with two on 2026-12-31, so again nothing suggests that the setting outlasts a restart. It also shows no FBP switched off, where Linux's file switches one off in every mode. Our one strap does not change that, so with two TPCs the GPU would still differ from Linux by that unit. Whether this matters is the owner's to say; task 12.2 puts both readings in front of them.)

**Wished, 2026-12-31, and planned here:** full performance within safe power limits, to compare. Points 17 to 21 are new and follow from it; points 1, 2 and 5 change again.

Still open, each with a recommendation:

1. **Will you buy a meter for the 19 V side?** Still recommended. Neither the target nor the full-performance stages wait for it (decision 18). It is needed for P0, for R5 and for any figure about the whole board: the carrier's share and the supply's margin. A meter at the wall also serves: it reads higher by the supply's loss, which errs on the safe side.
2. **Which ceiling at the meter, once there is one?** Now only for P0 and R5. Recommended as before: 25 W at the meter until the rest's share is measured, then 25 W plus that share and never above 35 W; no stage after a reading above 32 W. Decision 9 has the reasons.
3. *(Replaced by the decision of 2026-12-31.)*
4. **CPU or GPU first.** Recommended: S0 to S3 on the board first, with T0 at S0's visit. The target stages do not wait for them. S4 and S5 are written on the PC meanwhile.
5. **More CPU cores?** Recommended: up to 4 cores for the CPU-alone answer after T1 and T3, one more for each attended boot, the sensor read at each, the GPU's channel idle. Cores 5 to 8 as stage F5, after Linux was read with 8 busy cores in its 25W mode.
6. **Fewer guard checks in the timed answer.** Recommended: bands and ring once for each token; the sign in each row for every launch; the second pass in full. After an independent review.
7. **A bound instead of equal bits in S6.** Recommended: accept, by decision 7.
8. **Tasks move here.** Recommended: yes, by decision 11. With it goes the agreement that the five requirements of decision 12 are changed in their own changes.
9. *(Answered yes on 2026-12-31; see above.)* What was asked: Linux ran two of the four TPCs at 612 MHz. We run four. Four at 612 MHz would be more than Linux ran, no reading covers it, and none of NVIDIA's budgeted modes does it. Linux switches the two off with one message to the power controller before the GPU starts (message 68, "set a strap"). The registers behind it are called "fuse control" by NVIDIA; as far as the sources say they only stand in for fuse values until the GPU restarts, no fuse is burnt, and the bare board has always shown four TPCs again after Linux ran with two. What follows from the yes: that one message with Linux's value, first at 306 MHz, and 612 MHz only with two TPCs on. If the firmware refuses it, or the GPU does not come up with two, the GPU stays at 306 MHz with four in the target stages, the table says "not equal clocks for the GPU", and the question comes back. Four TPCs above 306 MHz come only in F2, at 408 MHz.
10. **If the module's sensor cannot be read on the bare board,** or only after changing pin settings that UEFI left. Recommended: then no clock is raised by us and no pin is changed; the question comes back. The one exception we would propose then is to hold the memory at 2133 MHz, which the firmware already does by itself; the owner decides that when it arises. (V2, 2027-01-01: it did not arise. The sensor was read, and no pin was changed.) **Answered on 2027-01-01, see point 24:** nothing is raised, and no exception.
11. **The limits of decision 15:** fall back at 12 W, 2.4 A, a rise of 3 W in a step, 4.75 V or 70 °C; stop at 25 W, 4.8 A or 85 °C. Recommended: accept. They are ours, set from Linux's reading with room; the owner may set them lower. (Since V2, 2027-01-01: for 12 W and 2.4 A see point 23, answered the same day: 16 W and 3.2 A. Every look on serial kept the other figures.) **Answered on 2027-01-01, see point 24:** the other figures are accepted.
12. **If the boot firmware leaves the CPU faster than 1420.8 MHz.** It does: V1 read 1984 MHz in the working core, the highest rate the firmware allows (`docs/benchmarks/granite-orin-speed.md`). So this question is no longer an "if", and T3 waits for the answer. Recommended, as before: lower it to 1420.8 MHz for the comparison's runs, since that is the like-for-like figure and lowering is the safe direction; record both.
13. **One core while the GPU works.** Linux had four cores online in the GPU run. Recommended: keep our rule of one working core beside the GPU; four cores only for the CPU-alone answer. The comparison says so in its table.
14. **Is setting B of the comparison (Linux held down to our rates) still wanted?** Recommended: do C first; keep B as optional. That is `llm-host-comparison-v1`'s to record.
15. **May `check` read more under Linux, with root rights, changing nothing?** The CPU's and GPU's lists of rates, the memory's table, the sensor's other two channels and its configuration. Recommended: yes, at the next visit under Linux; it turns several "assumed" above into "measured".
16. **GPUSYS.** On the bare board this second GPU clock runs at 918 MHz, as the board starts it. Linux's driver is written to keep it at the GPC rate, so it was probably 612 MHz in the counted runs; nobody read it. Recommended: leave it as it is, read it under Linux at the next visit there (task 8.5), and decide then. Lowering it to Linux's rate would be the safe direction for power, but it is a clock our GPU start has never run at another rate. Until then the table says what each side had.
17. **Is "full performance within safe power limits" the 25W mode?** That is: all four GPU units at 408 MHz, the CPU at 1497.6 MHz, eight cores for the CPU-alone answer, the memory at up to 3199 MHz; the highest mode for which NVIDIA states a power budget for this module, and the budget is the module's own 25 W. Recommended: yes, by decision 18. It is less than the most the chip can do: that is MAXN, which NVIDIA calls unconstrained (point 21).
18. **Will you switch Linux to its 25W mode for one visit, so that its power is read there first?** `sudo nvpmodel -m 3`, the comparison's run of the same model and question on the GPU and once on the CPU alone with 8 threads, then `sudo nvpmodel -m 2`; either switch may ask for a restart. It changes Linux's mode for the visit and nothing else, and `check` must show the first look's mode afterwards. Recommended: yes, and early, since every F stage waits for it. Without it no F stage runs.
19. **Do you accept the limits of decision 19 for these stages?** Fall back at the lower of 20 W or 4.0 A and one and a half times what Linux drew in the 25W mode, at a rise above what Linux showed (5 W at most), at 4.75 V or 70 °C; stop, unchanged, at 25 W, 4.8 A or 85 °C. Recommended: accept. You may set them lower.
20. **May the memory be held at 3199 MHz, if Linux is seen there in the 25W mode?** It is the one F stage with a report against it: one AGX Orin, another board and release, whose power controller hung in memory training during restarts (sources table); nothing ties that to a rate request. Recommended: yes, in a visit of its own, only at a rate that Linux was seen at on this board and that the firmware's table holds, with a check that the power controller still answers. If Linux stays at 2133 MHz there, the stage is not run.
21. **After that, do you want MAXN's rates as well (918 MHz with four units, 1984 MHz)?** NVIDIA gives that mode no power budget and calls it experimental; under Linux the module's hardware slows the chip at 25 W there, and we do not know that it does without Linux. Recommended: not now. Ask again after F4, with its readings, and then only with a meter, a reading under Linux in MAXN for the same load (the comparison's script refuses that mode today, so that change would have to allow it), and the knowledge from T0 and T1 whether the module's alarms are armed on the bare board. Never 1173 MHz: Seeed warns that this carrier's cooling is not enough for it.
22. **The strap, while the GPU's power domain already reads "on".** New on 2026-12-31, from the review. Your yes to point 9 says "only before the GPU's power is on". On our board the power controller has answered "on" for that domain at every start, before our kernel asks for anything: the boot firmware asked for it. So, held to the letter, the strap is never sent, and the kernel now does hold it to the letter: T4 and T5 end with nothing changed. Three ways on, and none is built: (a) let the one strap go while the domain reads "on", before our kernel's own request for the GPU's power and before it switches a GPU clock on. Linux's order is the same, its state is not: see the answer below. Whether the strap then takes effect on our board is not known, since it is taken when the unit's reset is released and we do not know in which state the boot firmware left the GPU; the mask read afterwards says, and a GPU that does not show exactly two units is not used. (b) Ask the power controller to switch the GPU's domain off first, then send the strap, then ask for the power as today. That is a request we have never sent (message 66 with state "off"), and it is not on the list of what this change may send. (c) Neither: the GPU stays at 306 MHz with four units in the target stages, the comparison says "not equal clocks for the GPU", and the GPU's clock is first raised in F2 (four units at 408 MHz). Until you answer, (c) is what the kernel does.

    **Linux's order, read from the files on 2026-12-31** (by an independent reader, and checked again line by line; kernel 5.15.148 and NVIDIA's driver of L4T 36.4, lines in `sources.md`, "Target stages"). This is the answer to the question of fact, not the decision:
    - *Order:* at each resume Linux switches the power domain on, then the driver sends the straps, then it switches the clocks on. So Linux does send the strap while the domain is on.
    - *State:* that domain was off just before. Linux lets the GPU sleep with its power off by default. On our board the domain has read "on" since the boot firmware, and what the GPU has done since then is not known.
    - *Second path:* when the power mode is set, Linux sends the same straps at once, normally with the domain off, and the GPU wakes later. The files do not say which of the two sendings takes effect.
    - *Not found:* who releases the GPU's reset when the domain goes on.

    What it means for the three ways: (a) has Linux's order but not its state, and no source shows that the strap takes effect there; if it does not, the GPU shows four units, is not used in that boot, and no clock is raised. (b) is nearer to what Linux does, but the request "off" has never been sent on our board and would need your yes. (c) needs nothing.

    The earlier recommendation of (a) rested on the order alone, which is now confirmed, and not on the state, which differs. It is therefore withdrawn as a firm one: (a) remains the smaller step of the two that send the strap, as it adds no new kind of request, and its worst known result is a boot without the GPU. **Open: the owner decides.**

    **What V1 showed (2027-01-01, task 8.4).** Facts only; they decide nothing.
    - The GPU's power domain read "on" again before this kernel asked for it: `power: state 1, as last asked for. No proof`, in the GPU's step 1, which changes nothing. So, held to the letter, the strap would not have gone in this boot either.
    - The firmware knows the strap message: `message 68: known`. Whether it takes it from us was not asked.
    - Before our own requests the GPU's two clocks answered `not asked on by this side` (clocks 41 and 304), at 918 MHz each. Like the "on" of the power domain that is what was asked for, and no proof of the physical state. So V1 does not say whether the GPU was running, or its reset released, when our kernel started.
    - The GPU came up with all four TPCs and all FBPs (`mask 0x0` twice).

    Which of (a), (b) and (c) is right does not follow from this.

    **Answered by the owner on 2027-01-01: yes to (a).** The strap may go while the power controller reports the GPU's power as on. The conditions, as put to the owner: one message (id 3, value 0xC), once in a boot, before this kernel starts the GPU; first at 306 MHz; only at a visit with somebody at the board; the GPU is not used unless it shows exactly two units; and the next cold start must show four. Way (b), switching the domain off first, was not asked for and is not permitted. The code still holds to "off" and is changed in the image for V5.

23. *(Answered yes to (b) on 2027-01-01; see the end of this point.)* **The limits of 12 W and 2.4 A: today's load already goes above them. Do they stay?** New on 2027-01-01, from V2. This replaces the recommendation of point 11 for these two figures only.

    **Where they came from.** They are ours, not NVIDIA's (decision 15): 1.5 times the highest look under Linux. 1.5 x 8.04 W is 12.06 W and 1.5 x 1.59 A is 2.39 A. Decision 14 took Linux's reading as the measure because nothing had been measured on the bare board. That reading was 2 or 3 looks in each of 5 runs of half a second, and another load. Decision 19 sets the later stages by NVIDIA's own limits: 20 W or 4.0 A at most.

    **What they protect.** They are an early sign that something differs from what was expected, far below any harm. What the module itself takes is 25 W on average, 30 W for a moment, and 5 A. Our stop at 25 W or 4.8 A guards that and is not in question here. One thing counts for caution: V2 found no alarm set in the sensor for `VDD_IN`, and nothing shows that the firmware slows the chip at 25 W without Linux. So we count on our own fall back and stop alone, and those have been tried on the PC and in QEMU only: no boot on the board has needed them.

    **What V2 measured.** GPU at 306 MHz with four units, CPU at 1984 MHz, and the memory at 2133 MHz by the power controller's own choice:

    | | Power | Current | Share of the module's 25 W and 5 A |
    |---|---|---|---|
    | Mean of the minute, 46 readings | 10.79 W | 2.14 A | 43 % |
    | Highest look | 13.29 W | 2.63 A | 53 % |
    | Today's limits | 12 W | 2.4 A | 48 % |
    | Readings above both | 6 of 46, and one more look | | |

    **What follows if nothing changes.** T1 is not recorded, so the kernel does not offer T2, and each later stage needs the one before it. The spec also says that no stage that raises a rate runs while the present load is above the limit. And T2 would not get far if it were offered: it holds the memory at the rate it takes by itself under this load, and its 10 s at the rate before are about 50 looks, of which 6 or 7 would be above the limit (calculated from 6 of 46). So it would end before it asks for anything.

    | Option | Limits for one look | For | Against |
    |---|---|---|---|
    | (a) Keep them | 12 W, 2.4 A | Nothing to decide or build | The target stages do not run with this load |
    | (b) Raise them once, from our own reading | **16 W, 3.2 A** | 1.2 times the highest look (15.9 W, 3.16 A). 64 % of the module's 25 W and 5 A, and below decision 19's 20 W and 4.0 A. With 10 W assumed for the rest of the board it is 26 W at the supply (calculated), below the 35 W rule | The sign comes later, by 4 W |
    | (c) Keep 12 W for the mean of a second, and 16 W for one look | both | The module's 25 W is an average too | New code to write and review. A second with three high looks of five is above 12 W (calculated), so it would still end stages without need |
    | (d) Take decision 19's figures now | 20 W, 4.0 A | Would fit later stages too | 1.5 times what we have seen; a fault could add more than 6 W before anything falls back. Those figures were tied to a reading under Linux that does not exist yet |

    **Recommended: (b), for T1 to T5 only.** All else stays: the rise of 3 W in a step, 4.75 V, 70 °C, and the stop at 25 W, 4.8 A or 85 °C. Decision 15 says "Readings may lower them, not raise them". A yes to (b) sets that sentence aside once, by name; it holds again for the new figures.

    **Said plainly:** this would raise a limit after a run has missed it. So V2 does not pass afterwards. After a yes the two figures go into the code with their tests, an image also counts the looks (task 9.7), another reads both, and **boot B is run again**. Only if that run is within the limits is `t1` recorded. Boot A met every rule and need not be repeated.

    **Two smaller things to answer with it.** The minute ends after 120,000 launches, which was 46 s: recommended is to accept that as the minute. And for the reading under Linux in the 25W mode (point 18), the new finding is that a few looks can miss the high ones; the 10 looks a second already asked for there are needed.

    **Answered by the owner on 2027-01-01: yes to (b).** The early warning of T1 to T5 is 16 W and 3.2 A in one look. Every other row stays, and the stop stays at 25 W, 4.8 A or 85 °C. The owner also approved preparing boot B again: T1 with case 2's minute, at today's rates.

    **What this is, without varnish:** a limit of ours was raised after a run went over it. V2's boot B has not passed: it is judged by the limits it ran under, and the new ones do not make it a pass. The raise can be defended for these reasons, and no others:

    - the highest look, 13.29 W and 2.632 A, is 53 % of where the kernel stops (25 W) and 55 % of its 4.8 A; the new early warning leaves 9 W and 1.6 A to the stop;
    - the supply is rated 19 V and 3.43 A, which is 65 W. 16 W with 10 W assumed for the rest of the board is 26 W (calculated);
    - the chip was at 41.1 °C at most, with the next limit at 70 °C;
    - all 120,041 products were right, with equal bits;
    - no rate was raised by us. The old figures came from a few looks at another load under Linux.

    What speaks against it stays true: the warning comes 4 W later, the sensor holds no alarm of its own for `VDD_IN`, and the kernel's fall back and stop have not been needed on the board yet.

    **The minute** was not accepted at 46 s: it only needed a larger count, so it is made to last 60 s (decision 15, "After V2"). In the code: task 9.7.

    **Afterwards, the same day:** an independent reader said GO, and boot B was run again under the new limits. It passed: 13.265 W and 2.632 A at most in 300 looks over 60 s, none failed. This does not change what the morning's boot was: it missed the limits that it ran under. By those old limits the repeated boot would have missed, too.

24. **Decided by the owner on 2027-01-01: the remaining limits, and the one memory request of T2.** Both were put to the owner as written here, and the answer was "Yes":

    - *Limits:* back off at a rise of more than 3 W in a step, below 4.75 V, or at 70 °C; stop at 25 W, 4.8 A or 85 °C; raise nothing if the power sensor cannot be read. This answers points 10 and 11. With point 23 every row of decision 15's table now has a dated answer.
    - *The memory request:* one temporary request to the Orin's firmware to hold the memory at 2133 MHz during the attended test (client 2, in kHz, 2133000), knowing that the format of the message comes from a public project for another Orin model and that our board may refuse it.

    What the yes does not hold: any other rate, client or unit, a cap, a rate set on clock 31, the stages T3 to T5, and **the go for visit V3, which is still open**. It is asked separately, after the second review of task 10.3 has said GO.
25. **May T4, the GPU with two units and a higher clock, go before T3, the slower CPU?** New on 2027-01-01, from V3. The plan and the code ask for T3 first. V3's time split says that T3 makes our answers slower (by 27 % at most, calculated), because two thirds of the time are the CPU's; its use is the like-for-like table and nothing else. Recommended: yes, T4 first and T3 directly before T5. Nothing in T4 rests on T3: another clock, another limit row, the same looks. What changes is the power before the step: the CPU then still runs at 1984 MHz, above Linux's 1420.8 MHz, so the module starts from a higher figure. It is measured in the same boot, and the limits of decision 15 hold.
26. **May a speed stage's visit also hold the memory at 2133 MHz?** New on 2027-01-01. S0 to S4 are planned at the rates that the board chooses, and T2's yes was for one visit. Recommended: yes, as one boot more with `t2` in the stage file at each such visit, beside those without it, under T2's rules and limits. Without it every speed figure stays at 665.6 MHz, where the GPU's part looks larger than it will be.

## Risks / Trade-offs

- **A removed check hides a stray write** → decision 3; the second pass keeps all checks; a review before the board.
- **Several starts in one list behave otherwise than one** → the first board run is a compared pass; one group of three before the head's sixteen.
- **A wrong result is found later when results stay on the GPU** → each S6 part is its own stage; the second pass reads every kernel's result back.
- **Timers slow the launch they measure** → S0's answer rate is set beside B-gpu-answer-low; the timers can be compiled out.
- **A core that faults takes the board with it** → QEMU with a core that does not start and one that faults; the fan at full speed on any fatal error, as with one core.
- **A target stage overheats or overloads the module** → Linux's reading at the same rates; the module's sensor read four times a second; a fall back that needs nobody (decision 15); steps; one clock for each boot; a person at the power.
- **Four TPCs draw more at 612 MHz than Linux's two** → never four above 408 MHz; four at 408 MHz only in F2, after Linux was read with four at that clock (decision 18).
- **A full-performance stage brings the module near its 25 W** → it runs only at rates of the mode NVIDIA budgets at 25 W; Linux is read there first, and a look above 20 W there ends the plan for it; our fall back lies at 20 W or lower; the stop is not raised (decision 19).
- **The reading under Linux in the 25W mode is taken for more than it is** → it is one load on one day, as L-power is; it opens the stages, and the sensor on the bare board judges each of them.
- **Linux is left in the 25W mode after the visit** → the mode found is noted before, switched back by the owner, and `check` must show it; the bare board does not read Linux's mode at all.
- **"Full performance" is read as the most the chip can do** → decision 18 says that it is the 25W mode and that MAXN is not planned; the benchmark page names the mode beside every figure.
- **The strap for two TPCs does something we did not read** → one message, one id, one value, the ones Linux sends; first at 306 MHz; the GPU's mask read after it; four TPCs checked at the next cold start; the owner decides it by name.
- **Our GPU start, made for four TPCs, fails with two** → a failure of the start, not of the chip: the GPU is not used in that boot; first run at today's clock with every result compared.
- **The kernel hangs at a raised rate, and nothing falls back** → the rate is one Linux runs at; a person at the power at every run; the firmware's cut-off behind it.
- **The CPU's rail does not follow its rate** → the guide says hardware and firmware see to it, and Linux does nothing more than we do; one step to a rate Linux ran at, only inside the firmware's own range and on Linux's steps; looks before and after; every result compared. Not seen on our board, and named as such.
- **A look at the sensor disturbs it or the bus** → the kernel reads the configuration, the six measurement registers and two limit registers, and writes none; it never reads the register whose reading clears the alarm flags; the configuration and the alarm limits that the firmware set are never written. The I2C controller is set up by us and is gone after a power cut; no pin is changed.
- **The firmware's alarms are not armed without Linux** → asked at T0; our limits lie far below them and do not count on them.
- **The supply or the carrier is overloaded while the module's sensor reads low** → rated 65 W by the owner; 16 W for the module in the target stages and 20 W in the full-performance stages, plus an assumed 10 W for the rest, is less than half of it (calculated); the carrier's converter is not measured and its rating not looked up; a meter is still recommended.
- **R5 overheats or overloads** → not offered before owner decision 21; then P0 first, a burst with the meter, the ceiling of decision 9, 85 °C, one change per run, a person at the power.
- **The module draws more than its 5 A while the meter at 19 V still reads below 35 W** → the ceiling counts the whole reading as the module's until the rest is measured.
- **More cores overload the board before anything is measured** → S5 goes to the board after T1 and T3, one core for each run, four at most before Linux was read with eight busy cores (F0), and then one more for each run.
- **A stage leaves the board changed** → decisions 9 and 14; checked at the next cold start. Nothing is flashed, no fuse is touched.
- **Expected values are taken for promises** → each is marked calculated, inferred or unknown, and the benchmark page prints the logged value beside it.
- **Seven steps are too few** → 3 boots, and the longer question when it exists.

## Migration Plan

1. S0 merges and runs first; nothing else changes with it.
2. Each stage is behind a line of the stage file on the stick. Without the line the image behaves as step 10 does today.
3. Back out of a stage: remove its line, or start the older image.
4. The target stages are behind lines of the same file, one stage for each boot. The limit of 408 MHz in `kernel/src/tegra234/gpu.rs` becomes 612 MHz only together with the fall back of decision 15 and its tests, and a request above 306 MHz is let through only while the GPU shows two TPCs.
5. The full-performance stages are behind further lines of the same file. Their list of rates enters an image only when F0's reading is recorded in the repository; until then an F line is refused. With it, 408 MHz is also let through while the GPU shows four TPCs, and nothing else changes for four.
6. `orin-ga10b-compute-v1` gets one line under its group 10 that points here. Its own update removes the three tasks when the owner has agreed to decision 8.

## Open Questions

Each is an unknown with the measurement that resolves it. None changes the order of S0 to S3.

| Unknown | Resolved by |
|---|---|
| The split of the 230 us | S0's sums for each part |
| Whether a flush is busy at the first look | S0's count |
| The fixed cost of a launch on the GPU's side | S0's time for each shape, fitted |
| The split of the 17.5 ms among operators | S0's sums for each kind |
| The CPU core's rate under UEFI | Answered at V1: 1984 MHz by the core's rate register (N = 155); its two counters show 1996.7 MHz, 0.6 % more. S0's addition loop can confirm it |
| The memory's rate during the CPU-alone answer | S0's line |
| Whether loads of the vector, the TLB, latency or the GPC clock limit the kernel at 2133 MHz | A kernel variant without the vector, in case 2's harness; then T4 |
| Whether small matrices gain from more warps | The time for each shape from S0 |
| Whether the three flushes are needed after a launch | Decision 3's pair of runs |
| Whether a second core starts at EL2 | The first start in task 5.3's board run |
| Granite 350M's number of key/value heads | Read from the model's configuration in S4 |
| Power of the module at any stage | T1 at V2: 6.6 W idle, 10.79 W in the mean and 13.29 W at most in the minute, at today's rates; repeated the same day for 60 s: 10.65 and 13.27 W; then every stage |
| Which channel draws the power in the minute | Not planned: channels 2 and 3 are read once, at the start |
| How many looks of the minute are above the limits | Answered for the limits in force: none of 300 above 16 W or 3.2 A (boot B repeated, 2027-01-01). Above the old 12 W and 2.4 A: 6 of the 60 told; of all 300 not known |
| Power of the whole board | P0, when a meter exists |
| What Linux runs at in its 25W mode under our load (GPU, CPU and memory rates, units, cores), and what the module draws there, on the GPU and with 8 busy cores | F0 |
| Whether four TPCs at 408 MHz give our kernels more than two at 612 MHz | Case 2 at F2, beside T4's last step |
| What the carrier's converter can give at 5 V | Its documentation; not looked up. A meter beside the sensor shows its loss |
| Whether a memory floor holds and is given up again, and which unit and client number it needs | Answered at V3 (2027-01-01): client 2, in kHz; it holds, and it is given up about a second after the request |
| The memory's table of rates on our board | Answered at V1: 204, 665.6, 2133 and 3199 MHz |
| The CPU's rate after UEFI, and the number N for 1420.8 MHz | Answered at V1: 1984 MHz (N = 155) in the working core, and N = 111 |
| Whether the CPU rail's voltage follows N on the bare board as the guide says it does | Not readable on the bare board. T3's compared answers and looks are the only sign. Under Linux (task 8.5) the rails may be visible |
| Which GPC rates the power controller offers between 306 and 612 MHz | Answered at V1 for the three that were asked: 408, 510 and 612 MHz, each exactly |
| Whether the over-current alarms are armed without Linux, and the cut-off temperature | Answered at V1 in part: alarms 0, 1 and 2 slow the chip, and the cut-off is 105.0 °C. At which current they fire is open. V2: the sensor's two limit registers are at full scale, so the sensor gives no alarm |
| Whether the I2C controller of the sensor is clocked and its pins set after UEFI, and how the sensor is configured | Answered at V2: the pins are set, clock 49 went on when asked and runs at 136 MHz, the bus at 100 kHz, and the sensor is set up as after power on (0x7127). Whether the clock was on before is still not known |
| Whether our firmware takes the strap message for two TPCs from our kernel, and whether our GPU start works with two | V1: the message is known. V5 sends it, at 306 MHz |
| What GPUSYS was under Linux, and the FBP mask on both sides | Task 8.5 under Linux. On the bare board V1 read 918 MHz and the FBP mask 0x0 |
| Whether the sensor's alarm limits are set without Linux | Answered at V2: no, both are 0x7ff8 |
| Whether anything else uses the sensor's I2C controller while our kernel runs | Not readable. Assumed not; a look that fails counts as a limit |
| Whether two TPCs at 612 MHz give our kernels what four at 306 MHz give | Case 2 at T4's last step |
| The carrier board's own input rating, and the voltage it feeds the module | Its documentation; asked of the owner. `llm-host-comparison-v1`'s first check reads the voltage under Linux |
| How much of the reading at 19 V is not the module's (carrier, fan, stick, losses) | The meter beside the module's own sensor under Linux, fan at full speed |
| Whether the module's firmware slows CPU and GPU at 25 W without Linux | Not planned to be tried; we do not count on it |
| Whether GA10B runs a warp shuffle under our bare launch | The first compared pass of task 16.1's kernel on the board |
| The memory's rate that a request really gives | Case 2's reading rate at T2, beside the power controller's answer |
