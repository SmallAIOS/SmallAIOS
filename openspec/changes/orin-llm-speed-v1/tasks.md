# Tasks

> Each task says where it is done: **PC** (build PC, simulator, QEMU, the PC's GPU), **Board** (attended, on the Orin, a person at the power) or **Owner**. "B-…" names a logged value in design.md, "The baseline". Stages are those of design.md, "The stages". No task before group 9 changes a clock, and no task writes anything that outlasts a power cut. "Second pass" and "compared pass" always include step 10's comparison of the timed answer's logits with the second pass's, bit for bit; a board task passes only with it.

## 1. Owner decisions and housekeeping

- [ ] 1.1 (Owner) Decide the eight points of design.md, "Owner decisions"; verify each has a dated answer in proposal.md's table
- [ ] 1.2 (Owner) Get a meter for the 19 V side, or say that none will be bought; verify its type and where it reads are noted in the board guide. Needed for 7.3 and from group 8 on
- [ ] 1.3 (PC) Record the supply as 19 V 3.43 A in the board guide and in new benchmark pages, as the owner's stated rating and not a measurement; add a dated note beside the 2.34 A of `docs/benchmarks/granite-orin-ga10b.md`; verify no page of this change gives a power figure without "measured", "rated" or "calculated"
- [ ] 1.4 (PC) Add the stage file on the stick beside the step file, with one line for each stage and nothing done without it; verify in the simulator and in QEMU that an image without the file gives the same events as step 10 does today

## 2. Stage S0: measure

- [ ] 2.1 (PC) Add a sum of microseconds for each part of a launch (prepare, wait for the mark, each flush, read back, look beside, looks after PMU and errors) and the count of flushes busy at the first look; verify in the simulator that the parts add up to the reported time beside a launch within 5 %, and that the timers compile out
- [ ] 2.2 (PC) Add a sum of ticks for each kind of CPU operator around the decoder's walk, and the mean launch time for each of the five shapes; verify with the tiny Granite in QEMU that the sums add up to the walk's time within 5 %
- [ ] 2.3 (PC) Add the CPU core's rate from a loop of dependent additions, and the memory's rate at each answer on the CPU path as well, unless `llm-host-comparison-v1` has landed them; verify in QEMU that both lines appear with each answer and that only one change writes them
- [ ] 2.4 (PC) Independent review of 2.1 to 2.3: nothing judged by another read than is told, no look after the PMU delayed; verify findings are fixed before the visit
- [ ] 2.5 (Board) Run step 10 with the measuring image, 3 boots; verify the reference tokens, all products of the second pass compared with equal bits, and an answer rate not below B-gpu-answer-low (8.22 tokens/s); record every sum, the count of busy flushes, the CPU core's rate and the memory's rate at each answer in `docs/benchmarks/granite-orin-speed.md`
- [ ] 2.6 (PC) Write the split of B-beside (230 us) and of the 17.5 ms into design.md and set S1's and S4's expected values from it; verify each new expected value names the logged sum it comes from

## 3. Stage S1: less CPU work beside each launch

- [ ] 3.1 (PC) Poll the three flushes with 5 us pauses; verify the same registers in the same order in the simulator, and all QEMU boots of step 10
- [ ] 3.2 (PC) Fill the vector's place and the sign of each result row in bulk, write the vector at its own length, and clean each place once; verify with host tests that memory holds the same bytes as with the code before, for all five shapes
- [ ] 3.3 (PC) If the owner agreed to decision 6: in the timed answer compare the bands, and walk the ring's entries that a launch did not change, once for each token; keep the second reader's comparison of what is new for a launch before every doorbell; keep both for each launch in the second pass; verify in QEMU that a stray write in the timed answer ends it no later than that token's end, that the second pass finds it at its launch, and that a wrong new entry is refused before its doorbell in both
- [ ] 3.4 (PC) Write the table of what is judged for each launch, each token and each pass after 3.1 to 3.3, beside the one of step 10; have `orin-ga10b-compute-v1` change the requirements that design decision 12 names for S1, by its own update; verify an independent review finds no result that passes unjudged where it was judged before, apart from the rows the owner agreed to, and that that change still validates
- [ ] 3.5 (Board) Run step 10 with S1, 3 boots; verify the reference tokens and all products of the second pass with equal bits; record the time beside a launch against B-beside (230 us) and the goal of 100 us, and both rates against B-gpu-prompt (10.66) and B-gpu-answer (8.49)
- [ ] 3.6 (Board) One boot with the three flushes left out in the timed answer and kept in the second pass; verify equal bits in the second pass and equal logits between the two passes, or record that the flushes are needed and keep them

## 4. Stage S2: several launches in one submit

- [ ] 4.1 (PC) Build one list of commands for a named group of launches with independent inputs, and let the simulator refuse every other list; verify with host tests the command order for a group of 3 and of 16, and the refusal of a group in which one launch reads another's result
- [ ] 4.2 (PC) Give every result row of a group its sign before the submit and judge all rows after the one wait; verify in QEMU a group in which one launch does not run, one is late and one writes beside its rows
- [ ] 4.3 (PC) Run Granite 350M through groups on the PC's GPU; verify the reference tokens and that all 169 products of the first token have the CPU's bits
- [ ] 4.4 (PC) Independent reviews of 4.1 and 4.2, one of the memory and one of what is judged; have `orin-ga10b-compute-v1` say in "Launches obey the temperature rules" that the launches of a group run one after another and that a group is planned for at most 1 second; verify findings are fixed before the visit, that the simulator refuses a group planned for longer, and that that change still validates
- [ ] 4.5 (Board) First a compared pass with groups of 3 only, then with the head's 16, then the timed answer, 3 boots; verify the reference tokens and equal bits for every product; record submits for a step against 184 and the expected 113, and both rates against the medians recorded in 3.5

## 5. Stage S3: several prompt vectors in one pass (was task 10.1a of `orin-ga10b-compute-v1`)

- [ ] 5.1 (PC) Write the kernel that multiplies up to 8 vectors in one pass over the panels, each with the sums and order of `mv_panel`; verify on the PC's GPU against the CPU stand-in, called once for each vector, with 1, 5 and 8 vectors in Granite's shapes: every bit equal
- [ ] 5.2 (PC) Hand the prompt's pieces through the boundary without splitting them, the last piece shorter; verify in QEMU with the tiny Granite its reference tokens, and that the weights are read once for each piece
- [ ] 5.3 (PC) Extend the second pass to compare each vector of a piece; verify in QEMU with one wrong vector of eight that serial names the vector and the product
- [ ] 5.4 (PC) Independent review of 5.1 to 5.3; verify findings are fixed before the visit
- [ ] 5.5 (Board) Compared pass first, then the timed answer, 3 boots; verify the reference tokens and equal bits for each vector; record prompt launches against 6,232 and the expected 856, and the prompt rate against B-gpu-prompt (10.66), the CPU's rate of the same boot (B-cpu-prompt, 12.39) and the calculated 27 to 35 tokens/s
- [ ] 5.6 (PC) Try pieces of 4 and 16 on the PC's GPU and choose one size for the board; verify the choice names the measured times it rests on

## 6. Stage S4: the CPU's operators

- [ ] 6.1 (PC) Append to the key/value cache in place; verify equal logits bit for bit with the code before, on the tiny Granite and on Granite 350M, and that the heap's peak is not above the 67 MiB logged in run 2
- [ ] 6.2 (PC) Keep operator inputs as numbers between operators and drop the bookkeeping that is rebuilt for each walk; verify equal logits bit for bit with the code before
- [ ] 6.3 (Board) Measure with S0's sums at the next visit; verify the reference tokens; record the time for each token's operators against the sum logged in 2.5

## 7. Stage S5: more CPU cores (tasks 5.3 and 5.4 of `orin-baremetal-llm-cpu-v1`, which stay there)

- [ ] 7.1 (PC) Add to that change's task 5.4 that the board run follows P0 and S0's CPU rate with the meter read at each count, and to its task 5.3 that workers write their rows in place; verify that change's `openspec validate` still passes and that nothing else in it is edited. *2026-12-31: both sentences are in that change's tasks 5.3 and 5.4 and it validates. Not ticked: the same commit applies its task 5.3, which also ticks 5.3 and adds "As built" to decision 9 of its design.md, so "nothing else in it is edited" is not true of the commit as a whole.*
- [x] 7.2 (PC) When its task 5.3 is done: answer the recorded question in QEMU with 1, 2, 4 and 8 cores; verify all logits have the same bits in the four runs. *2026-12-31, Granite 4.0 350M, `scripts/test-llm-cores.sh real`, after the review: four boots, each with a line `cores N`, and each prints the SHA-256 of its logits, the boot on 1 core too. Seven sums (one from the boot on 1 core; from the others the answer on 1 core and the one on all cores), all `a676da5e…5a2e`; the script fails unless they are one. The logits are those of all 8 positions of the answer (the prompt's and 7 steps), and in the boots on 2, 4 and 8 cores the kernel also compares each of them bit for bit. 1296 of 1296 large products were shared in each, and every started core wrote rows. Before the review the boot on 1 core printed no sum, so three boots were compared, not four: a reviewer found the clause narrowed, and it was.*
- [ ] 7.3 (Board) When its task 5.4 runs, and after 8.1 and 2.5 unless the owner decided otherwise in decision 5: one core more for each attended boot, GPU channel idle, the answer first on one core and then on all started ones; verify at each count the reference tokens, logits with the bits of the one-core answer of the same boot, and a meter reading at or below the ceiling of design decision 9; record both rates against B-cpu-prompt (12.39) and B-cpu-answer (6.08), the calculated 8 to 14 tokens/s for the answer, the CPU's and the memory's rate, the reading or "power: not measured", and the temperature against the 32.8 °C of run 2's CPU answer

## 8. Stage P0: measure power

- [ ] 8.1 (Board) With the meter at the 19 V side and the image of the last passed stage: read idle, the CPU's answer, the GPU's answer and 60 s of case 2; verify each reading is at or below the ceiling of design decision 9, or stop and record that no rate stage may run; record the readings, the meter's type, the memory's rate in case 2 (2133 MHz on 2026-12-30), rates and temperature in `docs/benchmarks/granite-orin-speed.md`, each beside the 24 W that `orin-ga10b-compute-v1` calculated
- [ ] 8.2 (PC) Close task 8.1 of `orin-ga10b-compute-v1` with a pointer to these readings; verify that change's power plan names the measured values instead of the calculated ones
- [ ] 8.3 (Owner) Set the ceiling for the rate stages again with the readings of 8.1; verify the figure and its date are in design.md, decision 9
- [ ] 8.4 (Board) Under Linux, at a visit of `llm-host-comparison-v1`, with the fan at full speed: read the meter beside the module's own input sensor, idle and under load; verify at least 3 pairs of readings; record the difference as the share that is not the module's, and that it was taken under Linux

## 9. Stage R1: memory rate (was task 10.1 of `orin-ga10b-compute-v1`)

- [ ] 9.1 (PC) Extend the power controller client for the memory rate message; first give the message and its rates a row in `orin-ga10b-compute-v1`'s `sources.md`; verify its encoding word by word against that row, and that only 2133 and 3199 MHz can be sent
- [ ] 9.2 (PC) Add the rate stage lines to the stage file: one rate changed in a boot, a burst of at most 10 s first, the end at 85 °C, no second request after a refusal, the rate before asked for at the stage's end; verify in the simulator and in QEMU each of these, two rates named at once, and a rate that is not on the list
- [ ] 9.3 (PC) Independent review of 9.1 and 9.2 and of the visit sheet; verify findings are fixed before the visit
- [ ] 9.4 (Board) R1, memory at 2133 MHz, only if 8.1 is recorded at or below the ceiling: burst with the meter read, then the compared pass, then the timed answer; verify the reading is at or below the ceiling, the reference tokens, equal bits in the compared pass, the temperature below 85 °C, and that the power controller answers after the stage; after a reading above 32 W record that no further stage runs; record the rate that the power controller reports, the reading rate against B-stream (12.86 GB/s) and B-case2 (24.83 GB/s), and both token rates against the last stage's medians
- [ ] 9.5 (Board) Cold start without a rate line after 9.4; verify serial shows GPC 306 MHz and memory 204 MHz at the start, as in B-rates

## 10. Stages R2 to R5: one rate for each visit

- [ ] 10.1 (PC) Add 408, 612 and 918 MHz for the GPC clock to the list of the stage file, each with its row in `sources.md`, and a refusal of 1173 MHz; verify in the simulator that each is sent only when the stage before it has a recorded power reading
- [ ] 10.2 (Board) R2, GPC at 408 MHz, as 9.4; verify as 9.4; record case 2's reading rate against the one of 9.4
- [ ] 10.3 (Board) R3, memory at 3199 MHz, as 9.4; verify as 9.4, and that the power controller still answers after the stage; record against 10.2
- [ ] 10.4 (Board) R4, GPC at 612 MHz, as 9.4, only with a dated owner decision taken after 10.3's reading, since the rate is outside NVIDIA's 25 W mode; verify as 9.4; record against 10.3
- [ ] 10.5 (Board) R5, GPC at 918 MHz, only if the reading of 10.4 leaves room below the ceiling for the stage's allowance, and with the owner's decision as in 10.4; verify as 9.4, or record that it was not run and why
- [ ] 10.6 (Board) Cold start without a rate line after each of 10.2 to 10.5; verify the rates of B-rates at the start

## 11. Stage S6: results stay on the GPU

- [ ] 11.1 (PC) Write the way to add across threads without shared memory, a sum for each warp by shuffle and a second kernel for the sums, with its stand-in on the CPU and a proven bound for its order that is no wider than `llm-operator-contract-v1`'s tolerance; verify on the PC's GPU against the stand-in bit for bit, that the bound is committed, and that the bare launch still refuses a kernel with shared memory
- [ ] 11.2 (PC) S6a: residual add and RMS norm as kernels whose results stay on the GPU, with the norm's bound committed first; verify on the PC's GPU the add's results bit for bit and each norm's result within the bound, the CPU computing from the inputs that the GPU had; the reference tokens; and in QEMU that a result outside the bound ends the compared pass
- [ ] 11.3 (Board) S6a: compared pass, then timed answer, 3 boots; verify the reference tokens and every result within its bound; record the CPU operators' time against the sum of 2.5 and the largest logit distance against run 2's 0.000082
- [ ] 11.4 (PC) S6b: the MLP's activation, as 11.2; verify as 11.2
- [ ] 11.5 (Board) S6b, as 11.3; verify as 11.3
- [ ] 11.6 (PC) S6c: rotary positions, attention and the key/value cache on the GPU, as 11.2, the cache registered as GPU memory with guards; verify as 11.2, and that the compared pass sets the GPU's cache against the CPU's at each step
- [ ] 11.7 (PC) Independent reviews of 11.6, one of the memory the GPU may now write and one of what is judged; verify findings are fixed before the visit
- [ ] 11.8 (Board) S6c, as 11.3; verify as 11.3
- [ ] 11.9 (PC) S6d: embedding, head and the choice of the token on the GPU; verify on the PC's GPU that the choice equals the CPU's from the same logits, also with two equal largest logits
- [ ] 11.10 (Board) S6d, as 11.3; verify as 11.3, and that serial names each kind of operator as the GPU's
- [ ] 11.11 (PC) S6e: one submit for a token; verify in the simulator the command order, and in QEMU a failure in the middle of a token that ends the answer with no token from the CPU
- [ ] 11.12 (Board) S6e: compared pass, then timed answer, 3 boots; verify the reference tokens and every kernel's result within its bound; record the whole pass against B-pass (4334 ms) and design.md's lower bound for the reading alone, which is no forecast, and both rates against the medians of the stage before

## 12. Record and finish

- [ ] 12.1 (PC) Give `llm-host-comparison-v1` the page's figures in its definitions, with rates, cores, temperature and power for each; verify each figure of `docs/benchmarks/granite-orin-speed.md` has starting, expected and measured value and the number of boots
- [ ] 12.2 (PC) Write the section on larger models into a proposal of its own once S3, R1 and P0 have figures; verify every figure in it names a logged value or says "not measured"
- [ ] 12.3 (PC) Update the board guide, `CLAUDE.md` and the roadmap; verify the documentation builds
- [ ] 12.4 (PC) Run formatting, lints, the default test group and all QEMU boots; verify all pass
- [ ] 12.5 (PC) Run `openspec validate orin-llm-speed-v1 --strict`; verify it reports valid
