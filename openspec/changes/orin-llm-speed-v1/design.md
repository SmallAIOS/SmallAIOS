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
| B-case2 | memory at 2133 MHz by the power controller's own choice; 24.83 GB/s; 28370 us in kernels for a token's 184 launches; 38.5 °C at most; 48 s | case 2 of step 9, 2026-12-30 |

**Where the 4334 ms go.** Only the first and the last row are measured.

| Part | ms | Share | Basis |
|---|---|---|---|
| CPU work beside the launches | 1730 | 40 % | 7,520 x 230 us, measured |
| Kernels reading weights | about 1320 | 30 % | 1835 ms less the fixed part; inferred |
| Fixed cost of a launch on the GPU's side | about 515 | 12 % | 65 to 70 us each, from a fit of the shape times at 204 MHz; inferred |
| The CPU's operators, the choice of the token, serial | 769 | 18 % | the remainder, about 17.5 ms for each token |

**Corrections to the request that started this change**

| It said | The repository says |
|---|---|
| f32 weights, 704,643,072 bytes | BF16. The bytes are the panel copy of 352 million weights of 2 bytes. The model is in memory twice: the file and the copy |
| Kernels compiled with nvcc | Written in Rust. The pinned compiler makes PTX, `ptxas` makes the image. `nvcc` is only the fallback |
| The answer took 4334 ms | That is the whole timed pass, prompt and answer. The answer's 7 steps took 824 ms |
| Supply 19 V 2.34 A (in the benchmark record) | The owner states 19 V 3.43 A, 65 W, on 2026-12-31 and trusts that figure. It is a rating, not a measurement of what the board draws |

**Two readings of the code disagreed** on how the three flushes after a launch are waited for. Checked for this plan: `finish.rs` calls `flush` three times; `first_context.rs` waits through `until` and `wait`, which pauses `MARK_ROUND_US` = 100 us between looks. So a flush that is still busy at the first look costs 100 us. Whether one is ever busy at the first look is not known.

**Rules that stand.** From `orin-ga10b-compute-v1`: at most 35 W planned at the supply; no GPC clock above 408 MHz and no memory rate above UEFI's without a power measurement of the same load; one rate per run; never 1173 MHz; one CPU core while the GPU works; a person at the power for each run; the page tables are the only fence around the GPU. From the owner: nothing irreversible on the only board.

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

"Bits equal" means equal to the CPU stand-in that adds in the kernel's order, as in step 10. "Reference tokens" are 791, 6864, 315, 9822, 374, 12366, 13 and the end. "Second pass" is the pass of step 10 in which the CPU compares every result of the GPU.

### Speed stages: no new hardware, clocks as the board chooses them today

| Stage | What | Starts from | Expected, and its basis | Check of the answer | Needs |
|---|---|---|---|---|---|
| S0 | Timers and rates on serial. No change of behaviour | Nothing is known about the split of B-beside or of the 17.5 ms | No gain. The parts of a launch add up to its "beside" figure within 5 % (our margin). Answer rate not below B-gpu-answer-low, 8.22 | Reference tokens; second pass as in step 10 | One visit |
| S1 | Less CPU work beside each launch | B-beside, 230 us; 1730 ms of B-pass | Unknown until S0. Our target is 100 us. If it is reached: 978 ms less, prompt about 13.9 and answer about 10.7 tokens/s (calculated from B-launches) | Bits equal in the second pass. The table of what is judged changes: decision 3 | S0; a review; one visit |
| S2 | Several launches in one submit where they share an input | 184 submits for a step, 168 for a prompt token (B-launches) | 113 and 112 submits. Gain in ms unknown until S0 gives the cost of a wait and its flushes. An earlier estimate, before S1: about 16 % for each token | Bits equal in the second pass | S0; new command order in the simulator; one visit |
| S3 | A kernel that takes up to 8 prompt vectors in one pass (was task 10.1a) | B-gpu-prompt, 10.66; 6,232 launches for the prompt | 856 launches. About 28 to 31 tokens/s, calculated with today's cost of a launch. Unknown: whether the kernel is still limited by memory with 8 times the arithmetic for each byte | Bits equal for each vector, if each keeps its sums and their order. Prompt rate above B-cpu-prompt of the same boot, or the stage is recorded as no gain | New kernel; PC's GPU; one visit |
| S4 | The CPU's operators: cache appended in place, no conversion to bytes and back, less bookkeeping | About 17.5 ms for each token (remainder, not measured) | Unknown, measure first with S0's sums for each kind of operator | Bits equal to the code before, logits included, since no sum changes its order | PC only; measured at the next visit |
| S5 | More CPU cores for the CPU-alone answer (tasks 5.3, 5.4 of `orin-baremetal-llm-cpu-v1`) | B-cpu-prompt 12.39, B-cpu-answer 6.08 | Answer about 14 tokens/s with 7 workers at the present memory rate (calculated: products 147 of 164 ms, 2.5 to 3 times faster). Prompt: products 6 to 7 times faster; the whole rate is unknown until S0 gives the operators' share | Bits equal: only whole rows are shared out, each row is summed on one core in the same order | QEMU first; one core more for each attended run; decision 8 |
| S6a | Residual add and RMS norm on the GPU, results stay there | The CPU's 769 ms of B-pass, about 18 % | Unknown for each part alone; S0 gives each kind's share | Stated bound against the CPU for each result (rsqrt), reference tokens, logit distance printed | Reductions on the GPU: decision 6 |
| S6b | The MLP's activation on the GPU | as S6a | as S6a | Stated bound (exp), reference tokens | S6a |
| S6c | Rotary positions, attention and the key/value cache on the GPU | as S6a | as S6a | Stated bound, reference tokens; the cache on the GPU compared with the CPU's in the second pass | S6b |
| S6d | Embedding, head and the choice of the token on the GPU | 100,352 logits read back for each token today | Unknown | The chosen token equals the CPU's choice from the same logits; logits read back in the second pass | S6c |
| S6e | One submit for a token | 113 submits for a step after S2 | With S1 to S3 and S6 at today's clocks about 1320 ms of B-pass remain, over 3 times (inferred from the table above) | Reference tokens; second pass compares every kernel's result | S6d |

### Power measurement, then rate stages: separate, attended, later

| Stage | What | Starts from | Expected, and its basis | Limit | Way back |
|---|---|---|---|---|---|
| P0 | Measure the power of the present load with a meter at the 19 V side: idle, the CPU's answer, the GPU's answer, 60 s of case 2 | Nothing measured | A figure for each; no gain | The plan's 35 W. Above it: stop, and no rate stage | Nothing changes |
| R1 | Hold the memory at 2133 MHz (was task 10.1) | 665.6 MHz and B-stream, 12.86 GB/s, in the answer | Kernels' reading part about 3 times faster. Basis: B-case2, where the same 184 launches took 28 ms in kernels against 147 at 204 MHz | 35 W measured in a burst of at most 10 s first; 85 °C | Power cut: UEFI's rates return |
| R2 | GPC clock 408 MHz | 306 MHz (B-rates) | Unknown, measure first: repeat case 2 at 408 | as R1 | as R1 |
| R3 | Memory at 3199 MHz | 2133 MHz of R1 | Unknown on our board. Others report up to 44 % on work limited by memory; that is their board under Linux | as R1. One report of a power controller failure at this rate on an AGX | as R1 |
| R4 | GPC clock 612 MHz | 408 MHz of R2 | Unknown, measure first | as R1 | as R1 |
| R5 | GPC clock 918 MHz | 612 MHz of R4 | Unknown, measure first | as R1. May pass 35 W; then it is not run | as R1 |

A rate stage is run only if the stage before it has a recorded power figure at or below the limit.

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

May run less often in the timed answer, by owner decision 6: the comparison of the guard bands and the second reader's walk of the ring, once for each token.

Stays for every launch: the sign in each result row that says "nobody wrote here", the wait for the mark by one aligned read, all cache maintenance that step 6 showed is needed, the look after the PMU within 100 ms. The second pass keeps every check it has.

Whether the three flushes are needed at all after a launch that already writes the shader caches back is not known. It is tried the way step 6 tried cleaning: a run with them and a run without, both compared in a second pass. Until then they stay.

*Alternative:* drop the guards in the timed answer altogether. Rejected: the page tables are the only fence, and a stray write would then be found a whole answer later.

### 4. Several launches in a submit only where inputs are independent
q, k and v of a layer read the same vector. The 16 pieces of the head read the same vector. These go into one list of commands with one wait at its end. Products whose input is another's result stay apart until S6. New on the board: more than one start before a wait for idle. So the simulator must refuse a list that the plan does not name, and the first run on the board is a second pass, in which every result is compared.

### 5. The prompt goes in pieces, as the CPU already takes it
The boundary between runtime and GPU already carries several vectors; they are split into single launches behind it. S3 puts a kernel there that reads each weight once for up to 8 vectors and keeps, for each vector, the sums and their order of `mv_panel`. So the stand-in on the CPU is the present one, called once for each vector. Eight is the starting size; the PC's GPU and then the board say whether 4 or 16 is better.

Tensor cores are not used: they would need the vector rounded to BF16 and give up equal bits.

### 6. Reductions on the GPU need a way to add across threads
Norm and attention add over a row. The bare launch refuses kernels with shared memory, because two descriptor fields have no source yet. Two ways:

- a warp shuffle, which needs no shared memory, and a result for each block that a second small kernel adds up;
- find the source for the two fields and allow shared memory.

The first is taken, since it adds nothing to what the GPU may reach. Its order of sums is new, so each such kernel gets its own stand-in on the CPU and a bound proven for that order.

### 7. A kernel that cannot keep the CPU's order gets a bound before it runs
For add, norm, activation and attention the GPU's exp and rsqrt differ from the CPU's. For each kernel the bound is derived and committed before its first board run. A result is judged against it in the second pass. Beside it: the tokens must equal the reference, and the largest logit distance from the CPU's answer is printed, as today. The logged distances of run 2, at most 0.000082, are the value a new stage is set beside; a stage whose distance is more than 10 times that needs a written reason before it counts (our margin).

### 8. Cores: workers compute rows and nothing else
The work stays in `orin-baremetal-llm-cpu-v1`. This change adds what the reading of the code found:

- The allocator has no lock. Workers therefore never allocate and write into their part of the output in place.
- A second core most likely starts at EL2 and needs the same way down to EL1 as the first. Not checked on this board.
- Cores are used for the CPU-alone answer only. With the GPU working, one core works, as the standing rule says.

More cores draw more power. The board is run one core more at a time, attended, with the temperature limit of the existing gate. Whether that may happen before P0 is owner decision 5.

### 9. Rates are asked for in one boot and are gone at the next
A line in a file on the stick names the rate stage, as the step file does today. Without it no rate is asked for. The request is a message to the power controller and is held nowhere. The first cold start after each rate stage checks this: GPC 306 MHz and memory 204 MHz at the start, as in B-rates.

The image offers a rate stage only if the repository records a power figure for the stage before it. The run begins with a burst of at most 10 s with the meter read by the person at the board; above 35 W the power is cut and the stage is recorded as not run. The stage also ends itself at 85 °C, on a refusal by the power controller, and on any wrong token. A refusal is not asked again.

The power controller moves the memory rate by itself today. Whether our request holds it, and whether it then falls again when the load ends, is not known; R1's first run says.

*Alternative:* the 408 MHz stage before the meter, which the standing rule permits. Not taken by default: owner decision 3.

### 10. The GPU is never silently replaced
A failed launch, a late mark, a closed gate or a result outside its bound ends the answer. The CPU does not finish it. Beside each answer serial names, for each kind of operator, whether the CPU or the GPU did it, and how many of each. An image that would run a stage on the CPU because the GPU part is missing does not offer the stage.

### 11. What moves from `orin-ga10b-compute-v1`

| Its task | Here |
|---|---|
| 10.1 memory rate message | R1, task group 9 |
| 10.1a several vectors in one pass | S3, task group 4 |
| 10.2 memory rate, GPU rate | R1 to R5 |
| 10.2 batched prompt | S3 |
| 10.2 tensor cores | Not planned: decision 5 |

That change's task 8.1 (power plan) stays there and is closed by P0's figures. Its tasks 7.6 and 11.x stay.

## Larger models: later work, not promised

The owner wants Granite 1B and 3B, then a model of about 20B, on this board's 16 GB. Nothing below is measured; it is arithmetic on logged values, and each line ends in a question.

**Memory.** Weights take 2 bytes each in BF16, 1 in 8-bit, half in 4-bit.

| Model | BF16 | 8-bit | 4-bit | Fits 16 GB |
|---|---|---|---|---|
| about 1B | 2 GB | 1 GB | 0.5 GB | Yes, even held twice as today |
| about 3B (6.8 GB quoted for the dense 3B) | 6 to 7 GB | 3 to 3.5 GB | 1.5 to 1.7 GB | BF16 only with one copy |
| about 20B | 40 GB | 20 GB | 10 GB | Only 4-bit, and only with one copy |

So before 3B: weights written to panels straight from the stick, with no second copy in memory. Before 20B: 4-bit weights, which are `llm-operator-contract-v1`'s.

**Speed.** A dense model reads all its weights for each token, so tokens/s are at most the reading rate divided by the model's bytes.

| Reading rate | 3B in BF16, 6.8 GB | 20B in 4-bit, 10 GB |
|---|---|---|
| 12.86 GB/s (B-stream) | 1.9 | 1.3 |
| 24.83 GB/s (B-case2) | 3.7 | 2.5 |
| about 81 GB/s (reported by others for an Orin under Linux at 3199 MHz; not ours) | 12 | 8 |

For such models the cost of a launch no longer matters, and the memory rate and the bytes for each weight decide. That is why R1 and R3 are in this plan although they gain little for the 350M.

**Loading.** Logged: 195 MB/s from the stick, 158 MB/s for SHA-256, 358 MB/s for the panel copy and its check. 10 GB would take about 51 s to read and 63 s to check, some two minutes. SHA instructions of the CPU are not used today.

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

1. **A meter for the 19 V side.** Recommended: buy one that sits in the supply line. A meter at the wall also serves: it reads higher by the supply's loss, which errs on the safe side. Without one, P0 and all R stages wait. No S stage waits.
2. **The 35 W ceiling.** The supply is now 65 W, so the supply is no longer the first suspect when the board goes dark. The heat and the module are what the ceiling protects. Recommended: keep 35 W until P0 has figures, then set the ceiling again with them.
3. **408 MHz before a meter.** `orin-ga10b-compute-v1` permits it at UEFI's memory rate. Recommended: wait. The gain is unknown, and S1 to S3 fill the visits until a meter is there.
4. **CPU or GPU first.** Recommended: S0 to S3 on the board first, since the owner wants the GPU and the gain is the largest known. S4 and S5 are written on the PC meanwhile; they touch other code.
5. **Cores before a meter.** Recommended: yes for the CPU-alone answer, one core more for each attended run, with the GPU's channel idle. No clock changes. Not with GPU launches until P0.
6. **Fewer guard checks in the timed answer.** Recommended: bands and ring once for each token; the sign in each row for every launch; the second pass in full. After an independent review.
7. **A bound instead of equal bits in S6.** Recommended: accept, by decision 7.
8. **Tasks move here.** Recommended: yes, by decision 11.

## Risks / Trade-offs

- **A removed check hides a stray write** → decision 3; the second pass keeps all checks; a review before the board.
- **Several starts in one list behave otherwise than one** → the first board run is a compared pass; one group of three before the head's sixteen.
- **A wrong result is found later when results stay on the GPU** → each S6 part is its own stage; the second pass reads every kernel's result back.
- **Timers slow the launch they measure** → S0's answer rate is set beside B-gpu-answer-low; the timers can be compiled out.
- **A core that faults takes the board with it** → QEMU with a core that does not start and one that faults; the fan at full speed on any fatal error, as with one core.
- **A rate stage overheats or overloads** → P0 first, a burst with the meter, 85 °C, one change per run, a person at the power.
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
| Granite 350M's number of key/value heads | Read from the model's configuration in S4 |
| Power at any stage | P0 |
| Whether a memory rate request holds | R1's first run |
| The carrier board's own input rating | Its documentation; asked of the owner |
