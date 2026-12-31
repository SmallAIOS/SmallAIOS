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

**Rules that stand.** From `orin-ga10b-compute-v1` (design decisions 15 and 24): at most 35 W planned at the supply; above 32 W measured, no further stage; no GPC clock above 408 MHz and no memory rate above UEFI's without a power measurement of the same load; one rate per run, and load begins with a short burst; never 1173 MHz; one CPU core while the GPU works; a person at the power for each run; the page tables are the only fence around the GPU. From `llm-host-comparison-v1` (design decision 7): the module's own input takes at most 5 A, about 25 W on a carrier that feeds it 5 V. From the owner: nothing irreversible on the only board.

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
| Model sizes: Granite 4.0 1B 3.26 GB and Micro (3B) 6.81 GB in BF16; gpt-oss-20b 13.76 GB | `orin-baremetal-llm-cpu-v1`, design.md | |
| 4-bit weights take about 4.5 bits each with their scales | `llm-operator-contract-v1`, design decision D6 | |

## Goals / Non-Goals

**Goals:**
- An order of stages by gain for each risk, each one small enough for one review and one board visit.
- A figure for each stage that a later reader can check against a named line of a log.
- Speed figures that `llm-host-comparison-v1` can set beside llama.cpp and vLLM without recalculating.
- A base for larger models: fewer submits, results that stay on the GPU, a prompt taken in pieces.

**Non-Goals:**
- A promise of any speed. Expected values are calculations until a board has logged them.
- Quantised weights, tensor cores, other models, the open assembler.
- Any change that outlasts a power cut.
- Cores and GPU working together. The rule of one core stays.

## The stages

"Bits equal" means equal to the CPU stand-in that adds in the kernel's order, with the kernel's fused multiply-adds, as in step 10. "Reference tokens" are 791, 6864, 315, 9822, 374, 12366, 13 and the end. "Second pass" is the pass of step 10 in which the CPU compares every result of the GPU. It always includes that step's other rule: the logits of the timed answer have the bits of the second pass's at every position (B-logits). Nobody compares the timed answer's own products, so this is the only check on them, and no stage may drop it.

Every expected value below is a calculation from logged values, marked as such, or the word unknown. None is a promise.

### Speed stages: clocks as the board chooses them today, and no new hardware except the meter for S5's board run

| Stage | What | Starts from | Expected, and its basis | Check of the answer | Needs |
|---|---|---|---|---|---|
| S0 | Timers and rates on serial. No change of behaviour | Nothing is known about the split of B-beside or of the 17.5 ms | No gain. The parts of a launch add up to its "beside" figure within 5 % (our margin). Answer rate not below B-gpu-answer-low, 8.22 | Reference tokens; second pass as in step 10 | One visit |
| S1 | Less CPU work beside each launch | B-beside, 230 us; 1730 ms of B-pass | Unknown until S0. The goal is 100 us, as `orin-ga10b-compute-v1` set it before step 10 (design decision 26); nothing measured says it can be reached. If it is: 978 ms less, prompt about 13.9 and answer about 10.7 tokens/s (calculated: 130 us less for each of 6,232 and 1,288 launches) | Bits equal in the second pass. The table of what is judged changes: decision 3 | S0; a review; one visit |
| S2 | Several launches in one submit where they share an input | 184 submits for a step, 168 for a prompt token (B-launches) | 113 and 112 submits (counted: three products become one in each of 28 layers, the head's 16 become one). Gain in ms unknown until S0 gives the cost of a wait and its flushes | Bits equal in the second pass | S0; new command order in the simulator; one visit |
| S3 | A kernel that takes up to 8 prompt vectors in one pass (was task 10.1a) | B-gpu-prompt, 10.66; 6,232 launches for the prompt | 856 launches (counted: 5 pieces of 168, and the head's 16). About 27 to 35 tokens/s, calculated: 856 launches at today's 230 and 68 us, the weights read 5 times and not 37, the kernel's time for a piece taken as 1 to 3 times that for one vector, and 17.5 ms on the CPU for each token. None of these parts is measured apart, and the last is the largest. Unknown: whether the kernel is still limited by memory with 8 times the arithmetic for each byte | Bits equal for each vector, if each keeps its sums and their order. Prompt rate above B-cpu-prompt of the same boot, or the stage is recorded as no gain | S0; new kernel; PC's GPU; one visit |
| S4 | The CPU's operators: cache appended in place, no conversion to bytes and back, less bookkeeping | About 17.5 ms for each token (remainder, not measured) | Unknown, measure first with S0's sums for each kind of operator | Bits equal to the code before, logits included, since no sum changes its order | PC only; measured at the next visit |
| S5 | More CPU cores for the CPU-alone answer (tasks 5.3, 5.4 of `orin-baremetal-llm-cpu-v1`) | B-cpu-prompt 12.39, B-cpu-answer 6.08 | Answer between about 8 and 14 tokens/s with 7 workers, calculated: one core reads the 0.70 GB of a step in about 147 ms (164 ms less the 17.5 ms above; inferred), 4.8 GB/s. More cores cannot read faster than the memory gives: 12.86 GB/s were logged at 665.6 MHz (B-stream), and at 204 MHz about 6.5 GB/s are possible by calculation. The memory's rate in the CPU's answer was never logged. Prompt: unknown until S0 gives the operators' share | Bits equal: only whole rows are shared out, each row is summed on one core in the same order | QEMU first. On the board after P0 and after S0's CPU rate; one core more for each attended run, the meter read at each; decision 8 |
| S6a | Residual add and RMS norm on the GPU, results stay there | The CPU's 769 ms of B-pass, about 18 % | Unknown for each part alone; S0 gives each kind's share | Add: bits equal. Norm: stated bound for each result (other order of the sum, rsqrt). Reference tokens, logit distance printed | Reductions on the GPU: decision 6 |
| S6b | The MLP's activation on the GPU | as S6a | as S6a | Stated bound (exp), reference tokens | S6a |
| S6c | Rotary positions, attention and the key/value cache on the GPU | as S6a | as S6a | Stated bound, reference tokens; the cache on the GPU compared with the CPU's in the second pass | S6b |
| S6d | Embedding, head and the choice of the token on the GPU | 100,352 logits read back for each token today | Unknown | The chosen token equals the CPU's choice from the same logits; logits read back in the second pass | S6c |
| S6e | One submit for a token | 113 submits for a step after S2 | Unknown. The GPU's time for the moved operators was never measured, so no figure for the whole is given. A lower bound, not a forecast: the kernels' reading alone is about 1320 ms of B-pass today, and about 360 ms if S3 reads the weights 12 times and not 44 (inferred) | Reference tokens; second pass compares every kernel's result | S6d |

In every S6 part the second pass works as in step 10: the CPU computes each kernel's result from the inputs that the GPU had, read back, and its results are only compared with, never used. So a bound is for one kernel and does not have to cover what earlier kernels added.

### Power measurement, then rate stages: separate, attended, later

| Stage | What | Starts from | Expected, and its basis | Limit | Way back |
|---|---|---|---|---|---|
| P0 | Measure the power of the present load with a meter at the 19 V side: idle, the CPU's answer, the GPU's answer, 60 s of case 2 | Nothing measured. Calculated in `orin-ga10b-compute-v1`: 24 W | A figure for each; no gain. If the power controller raises the memory to 2133 MHz in case 2 again, as on 2026-12-30, this is also the first figure for R1's load | The ceiling of decision 9. Above it: stop, and no rate stage | Nothing changes |
| R1 | Hold the memory at 2133 MHz (was task 10.1) | 665.6 MHz and B-stream, 12.86 GB/s, in the answer | Reading rate about 1.9 times B-stream, as in B-case2 (24.83 GB/s, logged at this rate with the same kernel). What that gives in tokens/s is unknown: reading is about 30 % of B-pass (inferred) | Ceiling of decision 9, read in a burst of at most 10 s first; 85 °C. The rate lies inside NVIDIA's 25 W mode | The rate before is asked for again; then a power cut, after which a cold start shows the rates of B-rates |
| R2 | GPC clock 408 MHz | 306 MHz (B-rates) | Unknown, measure first: repeat case 2 at 408 | as R1. The rate lies inside NVIDIA's 25 W mode | as R1 |
| R3 | Memory at 3199 MHz | 2133 MHz of R1 | Unknown on our board. One paper measured 44.5 % more time at 2133 than at 3199 MHz for a made-up product limited by memory, on an Orin NX under Linux (sources table) | as R1. Calculated in `orin-ga10b-compute-v1`: 33 W, which is above its 32 W rule; the reading decides. The rate lies inside NVIDIA's 25 W mode | as R1, and the power controller must still answer after the stage |
| R4 | GPC clock 612 MHz | 408 MHz of R2 | Unknown, measure first | as R1. Outside the 25 W mode's rates: only by a new owner decision after R3's reading | as R1 |
| R5 | GPC clock 918 MHz | 612 MHz of R4 | Unknown, measure first | as R4. Calculated at 33 to 38 W; if the reading before it leaves no room, it is not run | as R1 |

A rate stage is run only if the stage before it has a recorded power figure, and only if that figure leaves room below the ceiling for the stage's allowance. The allowance is the whole increase that `orin-ga10b-compute-v1` calculates for its kind (9 W for the memory from 204 to 3199 MHz, 5 W for the GPU up to 918 MHz), until readings of our own replace it. R1 needs none if P0's case 2 already ran at 2133 MHz: then its load is measured. After a reading above 32 W there is no further stage, as `orin-ga10b-compute-v1` rules. The burst is how "the power of the same load is measured first" is met with a meter: 10 s at most, the person reading, the hand on the power.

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

Each result carries GPC, memory and CPU rates, the number of cores, the highest temperature, and from P0 on the power. A value not measured is written as "not measured".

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
- **More cores draw more power, and nobody has measured how much.** That change asks only for attended runs and the temperature limit. Here the board run of S5 comes after P0, and after S0 has printed the CPU's rate: NVIDIA's 25 W mode holds 8 cores at 1497.6 MHz at most, and we do not know what UEFI leaves. One core more for each attended boot, the meter read at each count, the ceiling of decision 9, the existing temperature gate. The way back is the next boot: cores are started in each boot anew. Whether it may run before a meter exists is owner decision 5.

**How S5 is built (2026-12-31).** The design is decision 9 of `orin-baremetal-llm-cpu-v1`'s design.md, written before any code. What this change takes from it:

- *Why the bits are equal.* A result is one call of `dot` with one input row and one weight row (`onnx-rt/src/model_loader/dot.rs:8-27`). A core is given a run of whole weight rows, so each sum is formed by the same code in the same order, whichever core does it and however many there are. That needs the same kind of core and the same `FPCR` on all of them; both are checked when a core reports, and a core that differs is left out. The host's threads already split this way (`cpu_decoder.rs:810-842`), and their one test above the threshold compares 5 threads with 1 (`:1502-1523`). The test named for 1, 3 and 16 threads stays below the threshold and never shares (`:1457-1499`); S5 adds host tests that do.
- *In place.* With several input rows a core's results are columns of every row, not one piece of memory. The kernel loop writes them through a pointer with a stride; no worker has a buffer of its own and none allocates.
- *The check of the answer.* In a boot that asks for more cores, the answer on one core runs first, unchanged, and is the reference of that boot. Then the cores are started and the same question is answered on all of them. The kernel compares the logits of the first 8 positions bit for bit and names the first that differs. It also prints one SHA-256 over those logits for each answer, so that the four boots of task 7.2 can be set beside each other. The boot with one core prints its sum when the stage file says `cores 1` (added after the review of 2026-12-31: without it that boot printed none, and task 7.2 had three boots to compare, not four); without the line a one-core boot prints what it always did. The answer's line says on how many cores rows were written, counted where they are written, and the boot says how many of the large products were shared: a build that quietly used fewer cores passed the first tests. Task 7.3's "logits with the bits of the one-core answer of the same boot" is this comparison.
- *Asking for cores.* A line `cores N` of the stage file (task 1.4), 1 to 8; without it one core. An image without the GPU part needs the stage file's reader as well, which task 1.4 must allow for.
- *GPU.* Before a GPU step the cores are retired, so the compared pass, which computes on the CPU, runs on one core too. No path lets a core compute in place of the GPU (decision 10).
- *Heat.* "All work stops" ends the workers within one weight row of core 0's next look. "No new work" lets the answer finish, as today, but on core 0 alone: the bits stay, the speed does not, and the answer's line says from which step on. Such an answer's speed is in no table.
- *What is shared.* Products of at least 2^20 multiply-adds: q, o, the MLP and the head of Granite 350M, not k and v. The other operators stay on core 0. So the 17.5 ms beside the products (inferred, see the split of B-pass) are untouched by S5, and S4 is what shortens them.

### 9. Rates are asked for in one boot and are gone at the next
A line in a file on the stick names the rate stage, as the step file does today. Without it no rate is asked for. The request is a message to the power controller and is held nowhere. The first cold start after each rate stage checks this: memory 204 MHz as the board starts, and GPC 306 MHz after our own first request (its preset is 918 MHz with the clock off), as in B-rates.

**The ceiling.** A meter at the 19 V side reads module, carrier, fan and stick together. Two limits count: the 35 W of `orin-ga10b-compute-v1`, and the module's own input of 5 A, about 25 W at 5 V, which that plan did not know. The owner's supply of 65 W (rated) removes neither. Our meter cannot tell the module's share from the rest. So until the rest's share is measured, the ceiling at the meter is 25 W, as if all of it were the module's. That errs on the safe side. Once the rest is known (under Linux, the meter beside the module's own sensor, fan at full speed; a visit of `llm-host-comparison-v1` can do it), the ceiling is 25 W plus that share, and never above 35 W. This is our proposal; the figure is the owner's (decision 2), and task 8.3 writes it here with its date.

The image offers a rate stage only if the repository records a power figure for the stage before it. The run begins with a burst of at most 10 s with the meter read by the person at the board; above the ceiling the power is cut and the stage is recorded as not run. The stage also ends itself at 85 °C, on a refusal by the power controller, and on any wrong token. A refusal is not asked again. At its end the stage asks for the rate before, and the power is then cut, as after every passed GPU step.

Each rate and the message that asks for it enter the code only with a row in `orin-ga10b-compute-v1`'s `sources.md`, as that change rules for every power controller constant.

The power controller moves the memory rate by itself today. Whether our request holds it, and whether it then falls again when the load ends, is not known; R1's first run says. Under Linux a held rate was seen to be overridden while its read-back still showed the rate asked for (sources table). So the rate that counts is the one measured: R1 is called by the rate that the reading rate of case 2 fits, and not by the power controller's answer alone.

*Alternative:* the 408 MHz stage before the meter, which the standing rule permits. Not taken by default: owner decision 3.

### 10. The GPU is never silently replaced
A failed launch, a late mark, a closed gate or a result outside its bound ends the answer. The CPU does not finish it. `llm-operator-contract-v1` binds each kernel to a back end from an ordered list when a session is made. That is no contradiction as long as it happens before the answer and is told: the list decides once, serial says what it decided, and nothing changes hands afterwards. Beside each answer serial names, for each kind of operator, whether the CPU or the GPU did it, and how many of each. An image that would run a stage on the CPU because the GPU part is missing does not offer the stage.

### 11. What moves from `orin-ga10b-compute-v1`

| Its task | Here |
|---|---|
| 10.1 memory rate message | R1, task group 9 |
| 10.1a several vectors in one pass | S3, task group 4 |
| 10.2 memory rate, GPU rate | R1 to R5 |
| 10.2 batched prompt | S3 |
| 10.2 tensor cores | Not planned: decision 5 |

That change's task 8.1 (power plan) stays there and is closed by P0's figures. Its tasks 7.6 and 11.x stay.

### 12. Requirements of other changes that this one touches

Their specs are not in `openspec/specs/` yet, so this change cannot carry a delta for them. Each is changed in its own change, by its own update, before the stage that needs it runs on the board (tasks 3.4 and 4.4).

| Requirement of `tegra234-gpu-compute` | It says | Stage | What is asked |
|---|---|---|---|
| Products that nobody compares have a sign of their own | After the mark of each launch the memory beside the results is as before | S1 | In the timed answer the bands are compared once for each token; owner decision 6 |
| Memory of a launch is used again only when it has ended | The second reader compares the new content and all entries of the ring before the doorbell | S1 | The new content for every launch as today; the unchanged entries once for each token; owner decision 6 |
| A result counts only when it is in memory | A launch is finished when its writes are visible to the CPU | S1, task 3.6 | Unchanged unless the pair of runs shows that the three flushes are not needed; then its wording names what makes the writes visible |
| Launches obey the temperature rules | The gate is asked between launches; no second launch runs at the same time | S2 | The launches of a group run one after another on the one channel. The gate is asked before the group, and a group is planned for at most 1 second |
| Load stays within the power supply | 35 W at a 19 V, 2.34 A supply; one core while the GPU works | P0, R1 to R5 | The supply's figure is corrected to the owner's 19 V 3.43 A, rated. The 35 W, the measurement first and the one core stay. The module's 5 A is added |

`baremetal-llm-generation` (of `orin-baremetal-llm-cpu-v1`) is tightened only: S5 on the board waits for P0.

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

For such models the cost of a launch would matter little, and the memory rate and the bytes for each weight would decide. That is why R1 and R3 are in this plan although they gain little for the 350M.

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

1. **A meter for the 19 V side.** Recommended: buy one that sits in the supply line and shows the present power, so that it can be read within a burst of 10 s. A meter at the wall also serves: it reads higher by the supply's loss, which errs on the safe side. Without one, P0, all R stages and the board run of S5 wait. S0 to S4 and S6 do not.
2. **The ceiling.** The supply is rated 65 W by the owner's word, so it is no longer the first suspect when the board goes dark. That lifts neither limit: the 35 W of the GPU change, and the module's input of 5 A, about 25 W, which a meter at 19 V cannot see apart. Recommended: 25 W at the meter until the rest's share is measured, then 25 W plus that share and never above 35 W; and no stage after a reading above 32 W. Decision 9 has the reasons. If the owner keeps 35 W alone, the plan runs the same way with that figure.
3. **408 MHz before a meter.** `orin-ga10b-compute-v1` permits it at UEFI's memory rate. Recommended: wait. The gain is unknown, and S1 to S3 fill the visits until a meter is there.
4. **CPU or GPU first.** Recommended: S0 to S3 on the board first, since the owner wants the GPU and the gain is the largest known. S4 and S5 are written on the PC meanwhile; they touch other code.
5. **Cores before a meter.** Eight busy cores are the largest rise in power of all S stages, and nothing about it is measured: not the power, not the CPU's rate. Recommended: no. S5 is written and run in QEMU now and goes to the board after P0, one core more for each attended run with the meter read, the GPU's channel idle. If the owner wants it earlier: at most one core more for each visit, the temperature gate as today, and the record says "power: not measured".
6. **Fewer guard checks in the timed answer.** Recommended: bands and ring once for each token; the sign in each row for every launch; the second pass in full. After an independent review.
7. **A bound instead of equal bits in S6.** Recommended: accept, by decision 7.
8. **Tasks move here.** Recommended: yes, by decision 11. With it goes the agreement that the five requirements of decision 12 are changed in their own changes.

## Risks / Trade-offs

- **A removed check hides a stray write** → decision 3; the second pass keeps all checks; a review before the board.
- **Several starts in one list behave otherwise than one** → the first board run is a compared pass; one group of three before the head's sixteen.
- **A wrong result is found later when results stay on the GPU** → each S6 part is its own stage; the second pass reads every kernel's result back.
- **Timers slow the launch they measure** → S0's answer rate is set beside B-gpu-answer-low; the timers can be compiled out.
- **A core that faults takes the board with it** → QEMU with a core that does not start and one that faults; the fan at full speed on any fatal error, as with one core.
- **A rate stage overheats or overloads** → P0 first, a burst with the meter, the ceiling of decision 9, 85 °C, one change per run, a person at the power.
- **The module draws more than its 5 A while the meter at 19 V still reads below 35 W** → the ceiling counts the whole reading as the module's until the rest is measured.
- **More cores overload the board before anything is measured** → S5 goes to the board after P0, one core for each run.
- **A rate stage leaves the board changed** → decision 9; checked at the next cold start. Nothing is flashed, no fuse is touched.
- **Expected values are taken for promises** → each is marked calculated, inferred or unknown, and the benchmark page prints the logged value beside it.
- **Seven steps are too few** → 3 boots, and the longer question when it exists.

## Migration Plan

1. S0 merges and runs first; nothing else changes with it.
2. Each stage is behind a line of the stage file on the stick. Without the line the image behaves as step 10 does today.
3. Back out of a stage: remove its line, or start the older image.
4. `orin-ga10b-compute-v1` gets one line under its group 10 that points here. Its own update removes the three tasks when the owner has agreed to decision 8.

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
| Whether loads of the vector, the TLB, latency or the GPC clock limit the kernel at 2133 MHz | A kernel variant without the vector, in case 2's harness; then R2 |
| Whether small matrices gain from more warps | The time for each shape from S0 |
| Whether the three flushes are needed after a launch | Decision 3's pair of runs |
| Whether a second core starts at EL2 | The first start in task 5.3's board run |
| Whether the device tree that UEFI publishes on the board lists the eight cores with `enable-method = "psci"`, and whether UEFI leaves them off | The first lines of S5's first board boot; `orin-baremetal-llm-cpu-v1`, decision 9 |
| Where the stage file lies for an image without the GPU part | Task 1.4. S5 reads its line `cores N` from `\gpu\stages.txt` in every image with `more-cores` (`arch/aarch64/src/cores.rs`, `read_stages`), with or without the GPU part; task 1.4 may keep or move that place |
| Whether an answer should end, and not go on with one core, when new work is refused in its middle | The owner; until then it goes on, as an answer on one core does today |
| What an idle core in `wfe` draws, and how long a core should look before it sleeps | S5's board run, with the meter |
| Granite 350M's number of key/value heads | Read from the model's configuration in S4 |
| Power at any stage | P0 |
| Whether a memory rate request holds | R1's first run |
| The carrier board's own input rating, and the voltage it feeds the module | Its documentation; asked of the owner. `llm-host-comparison-v1`'s first check reads the voltage under Linux |
| How much of the reading at 19 V is not the module's (carrier, fan, stick, losses) | The meter beside the module's own sensor under Linux, fan at full speed |
| Whether the module's firmware slows CPU and GPU at 25 W without Linux | Not planned to be tried; we do not count on it |
| Whether GA10B runs a warp shuffle under our bare launch | The first compared pass of task 11.1's kernel on the board |
| Whether the kernel could read the module's own power sensor, as Linux does | Not looked into; it would need a bus driver that does not exist here |
| The memory's rate that a request really gives | Case 2's reading rate at R1, beside the power controller's answer |
