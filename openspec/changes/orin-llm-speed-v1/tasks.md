# Tasks

> Each task says where it is done: **PC** (build PC, simulator, QEMU, the PC's GPU), **Board** (attended, on the Orin, a person at the power) or **Owner**. "B-…" names a logged value in design.md, "The baseline". Stages are those of design.md, "The stages"; "V1" to "V9" are the visits of its decision 16, "L-…" the values measured under Linux. Groups 8 to 13 are the target stages: they do not wait for groups 3 to 7, and 8.4 can share the visit of 2.5. No task before 10.4 changes a rate; 9.5 is the first that changes anything at all (it switches on the clock of the sensor's I2C controller and sets that controller up, for that boot only). No task asks for a rate above what Linux ran at before group 14 has a meter's reading, and no task writes anything that outlasts a power cut. "Second pass" and "compared pass" always include step 10's comparison of the timed answer's logits with the second pass's, bit for bit; a board task passes only with it.

## 1. Owner decisions and housekeeping

- [ ] 1.1 (Owner) Decide the open points of design.md, "Owner decisions" (1, 2, 4 to 16; the decision of 2026-12-31 is recorded); verify each has a dated answer in proposal.md's table. Points 9 to 12 are needed before 10.4, 11.3 and 12.6; point 16 after 8.5
- [ ] 1.2 (Owner) Get a meter for the 19 V side, or say that none will be bought; verify its type and where it reads are noted in the board guide. Needed for groups 14 and 15 and for cores 5 to 8 in 7.3, not for groups 8 to 13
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

- [ ] 7.1 (PC) Add to that change's task 5.4 that the board run follows T1 and T3 with the module's sensor read at each count, four cores at most before a meter, and to its task 5.3 that workers write their rows in place; verify that change's `openspec validate` still passes and that nothing else in it is edited
- [ ] 7.2 (PC) When its task 5.3 is done: answer the recorded question in QEMU with 1, 2, 4 and 8 cores; verify all logits have the same bits in the four runs
- [ ] 7.3 (Board, V9) When its task 5.4 runs, and after 9.5 and 11.3: one core more for each attended boot up to 4, each started core's rate register written with the target's number before it computes and its rate measured, GPU channel idle, the answer first on one core and then on all started ones; verify at each count the reference tokens, logits with the bits of the one-core answer of the same boot, and looks at `VDD_IN` within the limits of design decision 15; record both rates against B-cpu-prompt (12.39) and B-cpu-answer (6.08), the calculated 8 to 14 tokens/s for the answer, the CPU's and the memory's rate, the sensor's highest reading, and the temperature against the 32.8 °C of run 2's CPU answer. Cores 5 to 8 only after 14.1, with the meter read at each count and the ceiling of design decision 9

## 8. Stage T0: read first

- [ ] 8.1 (PC) Give each message and number of design decision 13, "Read first", a row in `orin-ga10b-compute-v1`'s `sources.md`, and let the power controller client send exactly these beside what it sends today; verify each encoding word by word against its row, that an independent reader has compared each row with its cited line, and with a test over all message numbers, commands and clocks that nothing new which sets a rate, a parent, a state, a limit, a trip or a strap can be encoded
- [ ] 8.2 (PC) Print the T0 block: clocks 41, 304, 31 and 49, round rate for 408, 510 and 612 MHz, the memory's table, which commands of message 83 exist, the CPU's limits, the number in the working core's rate register and the rate from its two counters, the over-current status, the cut-off temperature, whether the firmware knows messages 68 and 83, and after step 10's GPU start the GPU's two mask registers (TPCs, FBPs); verify in QEMU with the extended stand-in, with a firmware that does not know a message (printed as "not known", nothing else changes), and that an image without the stage line prints none of it
- [ ] 8.3 (PC) Independent review of 8.1 and 8.2 against the cited lines; verify findings are fixed before the visit
- [ ] 8.4 (Board, V1) Cold start with the T0 line, then step 10 as today; verify the block is complete, the reference tokens, and that the rates after it are those before it; record every answer in `docs/benchmarks/granite-orin-speed.md`
- [ ] 8.5 (Board, under Linux, at a visit of `llm-host-comparison-v1`, reading only) Record the CPU's and the GPU's lists of rates, the rates of GPUSYS and GPC0 idle and under load, the TPC and FBP masks as the GPU shows them, the memory's table, channels 2 and 3 of the sensor, its configuration and its limit registers (never its mask/enable register), the fan's speed, and the core rails if Linux shows them; verify nothing on the board changed, by `check` before and after, and take the GPUSYS reading to owner decision 16
- [ ] 8.6 (PC) Write T0's answers into design.md: each "assumed" and "not known" of decision 13 becomes "measured" or stays with its reason; set the number N for 1420.8 MHz, T4's steps and the memory request (unit, client number, figure) from them; verify each names the logged line it comes from, and that a target the firmware does not offer is recorded as not reachable instead of replaced by a higher one

## 9. Stage T1: the module's own sensor on the bare board

- [ ] 9.1 (PC) Give the I2C controller at 0x0c240000 (its clock, its reset, its registers and their order) and the INA3221 their rows in `sources.md`, facts only, from Linux's drivers and TI's data sheet; include that register 0x0F is never read, because reading it clears the alarm flags, and whether a source for reading the two pins' settings exists; verify an independent reader checks each row against the cited line
- [ ] 9.2 (PC) Write the reader: the configuration, the six measurement registers and channel 1's two limit registers read, none written, register 0x0F never read, no pin setting changed, every wait limited, a failed look is "unknown"; verify with host tests against a made-up controller the voltage and current for known register values (5.064 V and 1.016 A, as `check` read under Linux), a missing answer, a bus that stays busy, and that neither a write to a register of the sensor nor a read of register 0x0F can be encoded
- [ ] 9.3 (PC) Write the limits of design decision 15 as a pure function of looks and time, with "fall back" and "stop" as results; verify each row of its table at its edge, two failed looks in a row, and the rise against the step before
- [ ] 9.4 (PC) Independent review of 9.2 and 9.3; verify findings are fixed before the visit
- [ ] 9.5 (Board, V2) T1 at today's rates: idle, the CPU's answer, the GPU's answer, 60 s of case 2; verify a look at least four times a second, the reference tokens, and every reading within the limits; if the sensor does not answer or its pins are not set, record that, change nothing more, and take owner decision 10 back to the owner; record the sensor's configuration and its two limit registers (0x7FF8 means no alarm is set in the sensor), all three channels, and the readings beside L-power (1.0 A idle, 1.59 A and 8.04 W at most under Linux)
- [ ] 9.6 (PC) Print `VDD_IN` with every answer from here on and give it to the record of each stage; verify in QEMU, and that a run without the sensor says "power: not measured"

## 10. Stage T2: memory held at 2133 MHz (was R1, and task 10.1 of `orin-ga10b-compute-v1`)

- [ ] 10.1 (PC) Extend the power controller client for the memory request that 8.6 chose; first give it its row in `sources.md`; verify its encoding word by word against that row, and that only the floor that gives 2133 MHz and its taking back can be sent: no cap, no rate on clock 31, no other client
- [ ] 10.2 (PC) Add the target stage lines to the stage file: one stage for each boot, offered only if the stage before is recorded as passed, steps with 10 s of load, looks, the fall back and the stop of design decision 15, the rate before asked for at the stage's end; verify in the simulator and in QEMU each row of the fall-back table with the old rate asked for again, a refusal that is not asked twice, a rate reported that was not promised, a rounding answer above the step (the step is not asked for), a fall back that gets no answer, no further answer or launch after a fall back, two stages named at once, and a rate above the target in the file
- [ ] 10.3 (PC) Independent review of 10.1 and 10.2 and of the visit sheets of design decision 16; verify findings are fixed before the visit
- [ ] 10.4 (Board, V3) T2, only with 9.5 recorded within its limits and owner decisions 10 and 11 answered: the floor, 10 s of case 2 with looks, the compared pass, the timed answer, the floor taken back; verify the looks stay within the limits, the reference tokens, equal bits in the compared pass, and that the power controller answers after the stage; record whether the memory's rate ever read above 2133 MHz (then the run is not "at the target"), the rate that the power controller reports, the reading rate against B-stream (12.86 GB/s) and B-case2 (24.83 GB/s), the highest look, and both token rates against the last stage's medians
- [ ] 10.5 (Board) Cold start without a stage line after 10.4; verify serial shows GPC 306 MHz and memory 204 MHz at the start, as in B-rates

## 11. Stage T3: the CPU at 1420.8 MHz

- [ ] 11.1 (PC) Compute the number for 1420.8 MHz from the power controller's answer and write it for each working core, and only if it lies within the answer's lowest and highest and on a step that Linux's rule gives (its row in `sources.md`); write the number read before back at the stage's end; verify in QEMU with the made-up register page the number written, a number outside the range or off the steps (nothing written), a target that is no whole number (the stage is not offered), a second core started (its register written before it computes), and the writing back after a fall back
- [ ] 11.2 (PC) Independent review of 11.1; verify findings are fixed before the visit
- [ ] 11.3 (Board, V4) T3, only with 8.6 done and owner decision 12 answered: the rate measured before, the write, the rate measured after, 10 s of the CPU's answer with looks, then the CPU's and the GPU's answer; verify the rate measured after lies within 5 % of 1420.8 MHz, the looks within the limits, the reference tokens and equal bits; record both rates before and after, both answers' token rates, and the highest look
- [ ] 11.4 (Board) Cold start without a stage line after 11.3; verify the CPU's number and measured rate are those of 8.4

## 12. Stage T4: the GPU's core clock to 612 MHz

- [ ] 12.1 (PC) Give the strap message its rows in `orin-ga10b-compute-v1`'s `sources.md`: message 68, command 1, id 3, value 0xC, the two mask registers, and the lines of NVIDIA's open driver and of the message definitions that design.md cites, facts only; verify an independent reader confirms each row against its cited line, including that the driver's own routines for TPCs are empty on the real chip, and writes down anything in those files that speaks for or against the setting being gone after a restart
- [ ] 12.2 (Owner) Answer owner decision 9 with 12.1's rows and 8.4's readings (whether the firmware knows message 68, the masks the GPU shows); verify the dated answer is in proposal.md and names the strap message
- [ ] 12.3 (PC) If the answer is yes: by a line of the stage file send the one strap before the GPU's power is switched on, read the GPU's mask after its start, and let the GPU start accept two TPCs; verify in the simulator the buffers and tables for two units, that no other id or value can be encoded and none after the GPU's power is on, a firmware that refuses (the GPU is not started), a GPU that still shows four (not used, no clock raised), and on the PC's GPU that nothing changes
- [ ] 12.4 (PC) Raise the highest GPC rate in the code from 408 to 612 MHz with its row in `sources.md`, the steps that 8.6 set, and a refusal of anything above; have `orin-ga10b-compute-v1` change "Load stays within the power supply" as design decision 12 says, by its own update; verify in the simulator that a rate above 306 MHz is sent only while the GPU shows two TPCs, that 612 MHz is sent only as the last step of the T4 line, that 918 and 1173 MHz cannot be encoded in this image, and that that change still validates
- [ ] 12.5 (PC) Independent review of 12.3 and 12.4; verify findings are fixed before the visit
- [ ] 12.6 (Board, V5) Two TPCs at 306 MHz, only with 9.5 recorded, owner decision 9 answered yes and 12.5 done: the strap, the GPU's mask, step 8's compared kernels, the compared pass, the timed answer, with looks; verify the GPU shows two TPCs, every compared result has equal bits, the reference tokens, and the looks within the limits; record case 2's reading rate and both token rates against four TPCs at 306 MHz, and the looks against 9.5's; then a cold start without a stage line, and verify the GPU shows four TPCs and the rates of B-rates
- [ ] 12.7 (Board, V6) T4 to 408 MHz, only with 12.6 passed: round rate's answer, the step, 10 s of case 2 with looks, the compared pass, the timed answer, 306 MHz again; verify the looks within the limits, the reference tokens, equal bits, and 306 MHz read back; record case 2's reading rate against the one of 12.6, the highest look, and both token rates
- [ ] 12.8 (Board, V7) T4 to 612 MHz step by step, only with 12.7 passed, as 12.7 at each step; verify as 12.7, and that the rate seen at the last step lies within 5 % of 612 MHz; record each step's highest look beside L-power, and case 2's reading rate at each step
- [ ] 12.9 (Board) Cold start without a stage line after 12.8; verify the rates of B-rates and four TPCs at the start

## 13. Stage T5: at the target, for the comparison

- [ ] 13.1 (Board, V8) All three rates at the target in one boot, with two TPCs, the recorded question on the GPU path and on the CPU path, 3 boots; verify the reference tokens, equal bits in the compared pass, the looks within the limits, and each rate seen within 5 % of L-gpu, L-memory and L-cpu, or record which is not; record medians, rates, GPUSYS, TPCs in use, cores, the highest look and temperature beside L-speed (17.77 and 710 tokens/s)
- [ ] 13.2 (PC) Hand design decision 17 to `llm-host-comparison-v1` for its own update; verify that change then has the setting, the 5 % rule for it and the tasks (a) to (f), and still validates

## 14. Stage P0: measure power with a meter (needed above the target only)

- [ ] 14.1 (Board) With the meter at the 19 V side and the image of the last passed stage: read idle, the CPU's answer, the GPU's answer and 60 s of case 2, each beside the module's sensor; verify each reading is at or below the ceiling of design decision 9, or stop and record that no R stage may run; record the readings, the meter's type, the difference to the sensor, rates and temperature in `docs/benchmarks/granite-orin-speed.md`, each beside the 24 W that `orin-ga10b-compute-v1` calculated
- [ ] 14.2 (PC) Close task 8.1 of `orin-ga10b-compute-v1` with a pointer to the readings of 9.5 and 14.1; verify that change's power plan names the measured values instead of the calculated ones
- [ ] 14.3 (Owner) Set the ceiling for the stages above the target again with the readings of 14.1; verify the figure and its date are in design.md, decision 9
- [ ] 14.4 (Board) Under Linux, at a visit of `llm-host-comparison-v1`, with the fan at full speed: read the meter beside the module's own input sensor, idle and under load; verify at least 3 pairs of readings; record the difference as the share that is not the module's, and that it was taken under Linux

## 15. Stages R3 and R5: above the target, one rate for each visit, with the meter

- [ ] 15.1 (PC) Only after 14.1 and 14.3 are recorded: add 3199 MHz for the memory and 918 MHz for the GPC clock to the list of the stage file, each with its row in `sources.md`, and keep the refusal of 1173 MHz; verify that no image built before this task can encode either rate, and in the simulator that each is sent only when 14.1 and the stage before it have a recorded meter reading and a dated owner decision
- [ ] 15.2 (Board) R3, memory at 3199 MHz, only with a dated owner decision taken after 14.1, since the rate is above what Linux ran at: burst of at most 10 s with the meter read, then the compared pass, then the timed answer; verify the reading is at or below the ceiling, the reference tokens, equal bits, the temperature below 85 °C, and that the power controller still answers after the stage; after a reading above 32 W record that no further stage runs; record against 13.1
- [ ] 15.3 (Board) R5, GPC at 918 MHz, or four TPCs above 306 MHz, only if the reading before it leaves room below the ceiling for the stage's allowance, and with the owner's decision as in 15.2; verify as 15.2, or record that it was not run and why
- [ ] 15.4 (Board) Cold start without a stage line after each of 15.2 and 15.3; verify the rates of B-rates at the start

## 16. Stage S6: results stay on the GPU

- [ ] 16.1 (PC) Write the way to add across threads without shared memory, a sum for each warp by shuffle and a second kernel for the sums, with its stand-in on the CPU and a proven bound for its order that is no wider than `llm-operator-contract-v1`'s tolerance; verify on the PC's GPU against the stand-in bit for bit, that the bound is committed, and that the bare launch still refuses a kernel with shared memory
- [ ] 16.2 (PC) S6a: residual add and RMS norm as kernels whose results stay on the GPU, with the norm's bound committed first; verify on the PC's GPU the add's results bit for bit and each norm's result within the bound, the CPU computing from the inputs that the GPU had; the reference tokens; and in QEMU that a result outside the bound ends the compared pass
- [ ] 16.3 (Board) S6a: compared pass, then timed answer, 3 boots; verify the reference tokens and every result within its bound; record the CPU operators' time against the sum of 2.5 and the largest logit distance against run 2's 0.000082
- [ ] 16.4 (PC) S6b: the MLP's activation, as 16.2; verify as 16.2
- [ ] 16.5 (Board) S6b, as 16.3; verify as 16.3
- [ ] 16.6 (PC) S6c: rotary positions, attention and the key/value cache on the GPU, as 16.2, the cache registered as GPU memory with guards; verify as 16.2, and that the compared pass sets the GPU's cache against the CPU's at each step
- [ ] 16.7 (PC) Independent reviews of 16.6, one of the memory the GPU may now write and one of what is judged; verify findings are fixed before the visit
- [ ] 16.8 (Board) S6c, as 16.3; verify as 16.3
- [ ] 16.9 (PC) S6d: embedding, head and the choice of the token on the GPU; verify on the PC's GPU that the choice equals the CPU's from the same logits, also with two equal largest logits
- [ ] 16.10 (Board) S6d, as 16.3; verify as 16.3, and that serial names each kind of operator as the GPU's
- [ ] 16.11 (PC) S6e: one submit for a token; verify in the simulator the command order, and in QEMU a failure in the middle of a token that ends the answer with no token from the CPU
- [ ] 16.12 (Board) S6e: compared pass, then timed answer, 3 boots; verify the reference tokens and every kernel's result within its bound; record the whole pass against B-pass (4334 ms) and design.md's lower bound for the reading alone, which is no forecast, and both rates against the medians of the stage before

## 17. Record and finish

- [ ] 17.1 (PC) Give `llm-host-comparison-v1` the page's figures in its definitions, with rates, cores, temperature and power for each; verify each figure of `docs/benchmarks/granite-orin-speed.md` has starting, expected and measured value and the number of boots
- [ ] 17.2 (PC) Write the section on larger models into a proposal of its own once S3, T2 and T1 have figures; verify every figure in it names a logged value or says "not measured"
- [ ] 17.3 (PC) Update the board guide, `CLAUDE.md` and the roadmap; verify the documentation builds
- [ ] 17.4 (PC) Run formatting, lints, the default test group and all QEMU boots; verify all pass
- [ ] 17.5 (PC) Run `openspec validate orin-llm-speed-v1 --strict`; verify it reports valid
