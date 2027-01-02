# Granite on the bare Orin: the speed stages, visit by visit

**OpenSpec change:** `orin-llm-speed-v1`
**Model:** `ibm-granite/granite-4.0-350m`, as in `granite-orin-ga10b.md`
**Board:** Seeed reComputer J4012, Jetson Orin NX 16 GB, firmware 36.4.7. Supply 19 V 3.43 A, 65 W: the rating as the owner states it, not a measurement

Each visit gets a section: what was run, what the log shows, and whether the
visit's rules were met. Power is given only as "measured", "rated" or
"calculated". V2 is the first visit that measured any, at the module's input.

## V1, stage T0: read first (2027-01-01)

**Task:** 8.4. One attended cold start, `t0` in `\gpu\stage.txt` and `10` in
`\gpu\step.txt`.
**Software:** SmallAIOS at `4fac108`, built with
`just build-kernel-uefi-rates-llm`, image SHA-256
`c71294860597a4aa91f091a5383e3d39efc9d8dd5281032a4109fe8dc4cb6766`. Both are
from the visit's sheet: the log carries neither.
**Serial log:** `2027-01-01-v1-t0.log`, SHA-256
`bb1a963a21b7db15b9f6838c67893f3f51847566acd007a882ed26f1b6cacce2`, not in the
repository. It is the source of every figure below.

**In short.** Stage T0 passed. It changed nothing, and step 10 then went as on
the visit before. What it found:

- The working core already runs at **1984 MHz**, the highest rate that the
  firmware allows. Linux had 1420.8 MHz in its 15W mode.
- The power controller offers 408, 510 and 612 MHz for the GPU's core clock
  exactly, and its memory table holds 2133 MHz.
- It knows the memory request, its command 2, and the strap message.
- No TPC of GPC 0 and no FBP is switched off. GPC 1 is off (`gpcs off: mask 0x2`),
  as on the visit before.
- Both pins of the power sensor's bus are set for it.
- The GPU's power domain again read "on" before the kernel asked for it.

### Did the visit pass?

Each rule of the visit's sheet, judged from the log:

| Rule | In the log | Met |
|---|---|---|
| The block says `complete`, and both mask lines are there | `stage t0: the block is complete but for the GPU's two masks of units …`; then, in the GPU's step 2, `units in force, TPCs of GPC 0 off: mask 0x0, so 0 off` and `units in force, FBPs off: mask 0x0, so 0 off` | yes |
| No `[rate]` line says `no answer` or `not read` | None of the 65 lines does. One says `refused` (below), which the rule allows. Five lines of the GPU's step 4 say `no answer`; they are not of this stage, and the log of the visit before has the same five | yes |
| The GPU's answer has the seven tokens, and 7400 of 7400 products have equal bits | `GPU answer tokens: [791, 6864, 315, 9822, 374, 12366, 13]`; `7400 of 7400, all within the bound, 7400 with the CPU's bits` | yes |
| The `clocks:` lines of the watch show 306, 918 and 204 MHz | 12 lines, all the same: `GPC 0 306000000 Hz, GPUSYS 918000000 Hz, memory 204000000 Hz` | yes |
| `DONE` came | once; the log ends 10 heartbeats later | yes |

Nothing that the sheet names as a reason to stop is in the log: the bus error
line says `no`, 188 heartbeats came and none is missing, with at most 1025 ms
between two, the fan turned at 6,178 rpm or more, and the chip was at 38.8 °C
at most. The boot firmware called it a cold start (`Boot-mode : Coldboot`).
How long the board had been without power before is not in the log.

### What the board answered

Every answer of stage T0. Lines on serial begin with `[rate]`.

| Question | Answer |
|---|---|
| Bus error (SError) pending at the CPU, before the first read of a register | no |
| Clock 41, the GPU's core (`gpc0clk`): rate | 918000000 Hz |
| its state | not asked on by this side |
| its info | parent 65536, 0 parents, flags 0x6; change of rate or parent denied: no; of state: no |
| Clock 304, the GPU's second clock (`gpusysclk`): rate | 918000000 Hz |
| its state | not asked on by this side |
| its info | parent 65536, 0 parents, flags 0x6; denied: no and no |
| Clock 31, the memory (`emc`): rate | 204000000 Hz |
| its state | not asked on by this side |
| its info | parent 65536, 0 parents, flags 0x6; denied: no and no |
| Clock 49, the sensor's bus controller: state | not asked on by this side |
| Clock 41, round rate for 408, 510 and 612 MHz | 408000000, 510000000 and 612000000 Hz, each "exactly" |
| Clock 41, highest rate at the lowest voltage | 471750000 Hz |
| Clock 31, highest rate at the lowest voltage | **refused, error -22** |
| Memory table (message 31) | 4 rates: 204000 kHz (a change to it takes 10370 ns), 665600 kHz (6000 ns), 2133000 kHz (90000 ns), 3199000 kHz (90000 ns) |
| Message 83, the memory request | known; its command 2 known; its command 3 known |
| CPU cluster 0, limits (message 67) | reference 38400000 Hz, input divider 3, post divider 1, N from 9 to 155, Linux's step 6; so 115200 to 1984000 kHz |
| N for 1420800 kHz, computed from them | 111: within the limits and on one of Linux's steps. Not written |
| Over-current alarms (message 84) | alarms 0, 1 and 2 slow the chip, 3 to 23 do not; each of the 24 has fired 0 times |
| Cut-off temperature of zone 8 | 105.0 °C |
| Message 68, the strap | known |
| Rate register of core 0 of cluster 0, at 0xe002000 | 0x9b, N = 155, which is 1984000 kHz |
| Rate from that core's two counters, at 0xe039000 | 1996712 kHz, 0.6 % above the number's |
| Pin of the bus's clock line, at 0xc302030 | 0x1460, set for the bus: yes |
| Pin of the bus's data line, at 0xc302040 | 0x460, set for the bus: yes |
| GPU, TPCs of GPC 0 that are off, at 0x820c38 | mask 0x0, so 0 off |
| GPU, FBPs that are off, at 0x820d38 | mask 0x0, so 0 off |

What the words mean and do not mean:

- **"Not asked on by this side" is not "off".** The answer is what this side
  asked for earlier, and may not reflect the physical state. Clocks 41, 304
  and 31 answer so too, and the memory was certainly running.
- **The same holds for the GPU's power.** The GPU's step 1, which changes
  nothing, says `power: state 1, as last asked for. No proof`, as on the visit
  before. This kernel had not asked for it yet.
- **"Known"** means that the firmware knows the message. Whether it takes it
  from this kernel was not asked.
- **The alarms** are switched on in the power controller. At which current
  they fire, and whether the sensor's own limits are set, T0 cannot see.
- **Linux's file** names one FBP as switched off in every mode
  (`fbp_pg_mask` 2). On the bare board none is. What the GPU showed under
  Linux was never read.

### The run beside the one before

Step 10 on both. The visit before is the second boot of 2026-12-31 (log
`2026-12-31-gpu-step10-run3.log`, not in the repository), with the image
before this stage existed.

| Measure | 2026-12-31, second boot | V1, 2027-01-01 |
|---|---|---|
| CPU alone: prompt, 37 tokens | 2983 ms, 12.40 tokens/s | 2977 ms, 12.43 tokens/s |
| CPU alone: answer, 7 steps | 1136 ms, 6.16 tokens/s | 1144 ms, 6.11 tokens/s |
| With the GPU: prompt | 3450 ms, 10.72 tokens/s | 3427 ms, 10.79 tokens/s |
| With the GPU: answer | 833 ms, 8.40 tokens/s | 822 ms, 8.51 tokens/s |
| The timed answer in all | 4322 ms | 4288 ms |
| Of it in 7,520 launches | 1821 ms, 242 us each in the mean | 1811 ms, 240 us each in the mean |
| The CPU's work beside each launch | 230 us | 228 us |
| Weights read by the kernels | 12.96 GB/s | 13.02 GB/s |
| Second pass, products with the CPU's bits | 7,400 of 7,400 | 7,400 of 7,400 |
| Logits of the timed answer against the CPU's | at most 0.000082 | at most 0.000082 |
| From leaving UEFI to `CUT THE POWER NOW` | 178 s | 178 s |
| Chip temperature, at most | 48.0 °C, started warm | 38.8 °C, started at 33.6 °C |

The speeds differ by at most 1.3 percent. T0 changed no rate, and step 10 set
the same 306 MHz as before, so no gain was expected.

**The rates that the power controller reports are the same at every place
where both logs show them:**

| Place | GPC 0 | GPUSYS | Memory |
|---|---|---|---|
| T0's block (V1 only) | 918 MHz | 918 MHz | 204 MHz |
| The GPU's step 1, after the CPU's answer | 918 MHz | 918 MHz | 665.6 MHz |
| Steps 5 to 9 | 306 MHz | 918 MHz | 204 MHz |
| Step 10, from the first token on | 306 MHz | 918 MHz | 665.6 MHz |
| The 120 s watch after it | 306 MHz | 918 MHz | 204 MHz |

The 306 MHz are this kernel's request in step 2, as before. The memory's rate
is the power controller's own choice.

### What this visit does not show

- **Power.** It was not measured; serial says `power: not measured` beside
  both answers. That is stage T1.
- **The CPU's rate after the block.** It was read once, near the start. No
  earlier visit read it, so whether it was 1984 MHz then is not known; the
  CPU's speed was the same.
- **The other cores.** Only the register of the working core was read.
- **Which client number the memory request needs,** and whether a floor holds.
- **Whether the strap would be taken, and would take effect.**

## V2, stage T1: the module's power sensor (2027-01-01)

**Task:** 9.5. Two attended cold starts, both with `t1` in `\gpu\stage.txt`:
boot A with step 10 (the model answers), boot B with step 9 and case 2 (the
minute of steady launches).
**Software:** SmallAIOS at `ad645aa`, built with
`just build-kernel-uefi-rates-llm`, image SHA-256
`6c9e9c86e1ae880757e71b8f32fc03ff9935bdbf01ab6cdb169774baa0e5a1a8`. Both are
from the visit's sheet: the logs carry neither.
**Serial logs**, not in the repository, the source of every figure below:

| Boot | Log | SHA-256 |
|---|---|---|
| A | `2027-01-01-v2a-t1.log` | `851121730edbbca20081fadab7ec72b79f450a59a373df72b7f0bbbc75d12469` |
| B | `2027-01-01-v2b-t1-minute.log` | `7725e7b2095d1e92cd9f67838fc6ecb2dfd3eff19ac22aa1711797e7578a39f7` |

**In short.** The sensor works on the bare board, and every result was right.
**V2 has not passed**, because boot B left the plan's limits table:

- Boot A met every rule. The module drew 10.60 W at most while the GPU worked.
- In boot B's minute it drew 10.79 W in the mean and **13.29 W, 2.632 A** at
  most. The plan's limits are 12 W and 2.4 A in one look. Seven of the looks on
  serial lie above both.
- That is just over half of what the module takes (25 W on average, 5 A). No
  product was wrong, nothing got hot, and no rate was raised by us.
- The limits are ours. Whether they stay is a question to the owner: point 23 in
  the change's design.md. Until it is answered no stage that raises a rate runs.
  *Answered later on 2027-01-01: 16 W and 3.2 A for T1 to T5; the stop stays at
  25 W, 4.8 A and 85 °C. This run is judged by the limits that it ran under, so
  boot B stays not passed, and it is run again with a new kernel. Nothing below
  was changed for the new figures.* *Run again the same day, and passed within the
  new limits: the section after this one.*

### Did the visit pass?

Each rule of the visit's sheet, judged from the logs:

| Rule | In the logs | Met |
|---|---|---|
| Both: `VDD_IN is looked at from now on` came | once in each | yes |
| Both: no line of the sheet's table but `no look came in time` | A: none. B: `outside the limits table, power at the module's input: 5.040 V, 2.616 A, 13.184 W; 39.3 C` | A yes, **B no** |
| Both: no look failed | A: 0 of 25 and 0 of 263. B: 0 of 25 up to the CPU's answer; for the minute this kernel prints no count | A yes; B as far as the log shows |
| Both: `no look came in time` never appeared | in neither log | yes |
| A: at least four looks a second between the two `power:` lines | 263 looks in 52 to 54 s, so 4.9 to 5.1 a second. The longest gap is 225 ms, below the 250 ms that would be noted | yes |
| B: four looks a second in the minute | cannot be judged, as the sheet says; only that no gap reached 500 ms | unproven |
| A: the seven tokens, and 7400 of 7400 with the CPU's bits | `GPU answer tokens: [791, 6864, 315, 9822, 374, 12366, 13]`; `7400 of 7400, all within the bound, 7400 with the CPU's bits` | yes |
| B: the matrix product is right, all the same N | `THE MATRIX PRODUCT IS RIGHT: 120041 of 120041, bits equal in 120041 of 120041` | yes |
| Both: every reading within 12 W, 2.4 A, 4.75 V and 70 °C | A: yes, 10.597 W, 2.096 A, 5.048 V and 39.4 °C at the worst. B: **13.286 W and 2.632 A**; 5.040 V and 41.1 °C are within | A yes, **B no** |
| Both: `DONE` came | in both | yes |

Two more points on task 9.5, which asks for more than the sheet:

- **The minute lasted 46.2 s, not 60 s.** It ends after 120,000 launches, as on
  2026-12-30 (48.0 s). The chip was still getting slowly warmer.
- So `t1` is not entered as recorded in the kernel (`RECORDED`), and 9.5 stays
  open.

Both starts were cold (`Boot-mode : Coldboot`). No heartbeat is missing in either
log, with at most 1090 ms between two, and the fan turned at 6,208 rpm or more.
How long the board was without power before each start is not in the logs.

### The sensor and its bus

The same in both boots, except for the readings:

| Question | Answer |
|---|---|
| Pins of the bus | 0x1460 and 0x460, both set for the bus, as at V1 |
| Clock 49: state before | not asked on by this side |
| Clock 49, on | done |
| Clock 49, rate | **136000000 Hz** |
| The bus | **100000 Hz**; the clock's rate was not changed |
| Reset 29, put on and taken off | done |
| Configuration | 0x7127, as after power on: three channels, measured without pause, no averaging |
| Critical and warning limit of `VDD_IN` | 0x7ff8 and 0x7ff8: **no alarm is set in the sensor** |
| Resets of the bus controller after a failed message | 0 up to the last `power:` line of each boot |

The first reading of all three channels, taken once at the start, before the model
was read:

| Channel | Boot A | Boot B |
|---|---|---|
| `VDD_IN`, the whole module | 5.064 V, 1.352 A, 6.846 W | 5.064 V, 1.360 A, 6.887 W |
| `VDD_CPU_GPU_CV` | 5.056 V, 0.408 A, 2.062 W | 5.056 V, 0.416 A, 2.103 W |
| `VDD_SOC` | 5.056 V, 0.600 A, 3.033 W | 5.056 V, 0.608 A, 3.074 W |

Channels 2 and 3 are not read again. So which part draws the power in the
minute is not known.

### Power at the module's input

All measured, at `VDD_IN`. Mean and lowest are of the lines that serial tells once
a second. "Highest" is that of all looks where a `power:` line gives it, marked
with a star, and otherwise of the lines told.

| Load | Boot | Lines | Mean | Lowest | Highest |
|---|---|---|---|---|---|
| Idle: the 20 s before the GPU is switched on | A | 20 | 6.55 W | 6.44 W | 6.93 W, 1.368 A |
| The same | B | 20 | 6.58 W | 6.52 W | 6.64 W, 1.312 A |
| The CPU's answer, with loading the model | A | 4 | 7.72 W | 7.40 W | 8.251 W, 1.632 A * |
| The same | B | 4 | 7.91 W | 7.64 W | 8.332 W, 1.648 A * |
| The GPU's answer | A | 5 | 9.49 W | 8.86 W | 9.89 W, 1.960 A |
| From the CPU's answer to the end of the second pass, all looks | A | | | | 10.597 W, 2.096 A * |
| **The minute of steady launches** | B | 46 | **10.79 W**, 2.137 A | 9.77 W | **13.286 W, 2.632 A** |
| The watch: GPU on, no work | A | 118 | 7.88 W | 7.81 W | 8.13 W |
| The same | B | 118 | 7.90 W | 7.81 W | 8.01 W |

Beside Linux on the same board (15W mode, llama.cpp, 2 or 3 looks in each of 5
runs): 1.0 A idle, 1.59 A and 8.04 W at most. So the bare board draws more when idle,
about 1.3 A: one core never sleeps, and nothing switches unused parts off. And
the minute goes 65 % above Linux's highest look. The loads are not the same.

### The looks above the limits

The limits are 12 W and 2.4 A. Of the 46 lines told once a second in the minute,
six are above both. The kernel's one line about the limits is a seventh look:

| After the heartbeat at | Power | Current | Chip |
|---|---|---|---|
| 35.0 s (the kernel's line) | 13.184 W | 2.616 A | 39.3 °C |
| 42.0 s | 13.184 W | 2.616 A | 39.6 °C |
| 51.0 s | 13.265 W | 2.632 A | 40.1 °C |
| 60.0 s | 13.224 W | 2.624 A | 40.5 °C |
| 65.0 s | 13.286 W | 2.632 A | 40.7 °C |
| 70.0 s | 12.781 W | 2.536 A | 40.9 °C |
| 78.0 s | 13.144 W | 2.608 A | 41.1 °C |

- **They come from the first seconds to the last.** The minute began after the
  heartbeat at 33.0 s and ended after the one at 79.0 s.
- **There are two groups and nothing between them:** 40 lines from 9.77 to
  11.23 W, and six from 12.78 to 13.29 W. A look is one sample of about a
  millisecond. That the high ones fall into a large product is likely, and not
  shown.
- **The true number is not known.** The kernel looks five times a second, tells
  one look a second, and tells each kind of limit only once in a boot. If the
  lines told are typical, about 30 of some 230 looks were above (calculated).
- **The current is not named on serial.** The kernel checks the power first, and
  each time both were above.

### The memory goes to 2133 MHz by itself

| Place | Boot A | Boot B |
|---|---|---|
| The GPU's step 1, after the CPU's answer | 665.6 MHz | 665.6 MHz |
| Its later steps, up to the long load | 204 MHz | 204 MHz |
| Step 10, from the first token on | 665.6 MHz | |
| The minute, at each look from about 5 s on, and right after it | | **2133 MHz** |
| The 120 s watch | 204 MHz | 204 MHz |

We asked for none of it. The GPU's clocks stood at 306 MHz (GPC 0, our request in
step 2) and 918 MHz (GPUSYS) at every look after step 2. So the 13.29 W belong to the load
that stage T2 wants to hold, with no clock raised by us.

| The minute | 2026-12-30 | V2, boot B |
|---|---|---|
| Launches, all with the CPU's bits | 120,000 | 120,000 |
| Time | 48,015 ms | 46,165 ms |
| Weights read by the kernels | 24.83 GB/s | **24.95 GB/s** |
| A token's 184 launches, in the kernels | 28,370 us | 28,231 us |
| Beside each launch | 243 us | 228 us |
| Chip temperature, at most | 38.5 °C | 41.1 °C, started at 39.5 °C |

### Speed and heat of boot A beside V1

| Measure | V1 | V2, boot A |
|---|---|---|
| CPU alone: prompt, answer | 12.43 and 6.11 tokens/s | 12.40 and 6.11 tokens/s |
| With the GPU: prompt, answer | 10.79 and 8.51 tokens/s | 10.75 and 8.38 tokens/s |
| Weights read by the kernels | 13.02 GB/s | 12.97 GB/s |
| Chip temperature, at most | 38.8 °C | 39.4 °C, both started at 33.6 °C |

The GPU's answer took 835 ms and not 822 ms. Whether the looks cost that, or it is
the usual spread, one run does not say.

### What this visit does not show

- **How often the limits were passed,** and the looks and the longest gap in the
  minute: the kernel must count and print them (task 9.7).
- **The power of the whole board.** The carrier, the fan and the stick are not in
  these figures.
- **Whether anything slows the chip at 25 W without Linux.** The sensor
  holds no limit for `VDD_IN`, so an alarm that rests on that would not fire. The
  limits of its other two channels were not read.
- **Power with a rate held or raised by us.** That is T2 and later.

## V2 repeated, stage T1: the minute within the new limits (2027-01-01)

**Task:** 9.5, its last open part. One attended cold start, `t1` in
`\gpu\stage.txt`, `9` in `\gpu\step.txt`, `2` in `\gpu\matrix.txt`: the minute of
steady launches, as in boot B above.
**Software:** SmallAIOS at `f413d3f`, built with
`just build-kernel-uefi-rates-llm`, image SHA-256
`28170e1dba134462fd306d88c28ad74c5a897c0480bfafbd03d7265ca7178f9c`. Both are
from the visit's sheet: the log carries neither. Serial and screen call it 0.2.1;
v0.3.0 was not merged into this branch yet.
**Serial log:** `2027-01-01-v2c-t1-minute.log`, SHA-256
`c5be08026ed15a3eb209e61e145b9c9134c4cabcc2468e42627f893c5ad2a257`, not in the
repository, the source of every figure below.

**In short.** This boot passed. With boot A above, **stage T1 has passed**.

- The module drew 10.65 W in the mean and **13.27 W, 2.632 A** at most, in 300 looks
  over 60.0 s. None failed.
- **It passed against limits that had been raised.** That morning's boot B missed
  the limits of then, 12 W and 2.4 A, and stays not passed. Afterwards, on the same
  day, the owner raised these two to 16 W and 3.2 A (decision 23 in the change's
  design.md). The load did not get lighter: **by the old limits this boot would have
  missed as well**, with at least six looks above both.
- The stop, 25 W, 4.8 A or 85 °C, was not changed and not reached.

### Did the boot pass?

Each rule of the visit's sheet, judged from the log:

| Rule | In the log | Met |
|---|---|---|
| 60,000 ms or more in both lines after the minute | `300 looks in 60022 ms`; `156534 launches in 60022 ms` | yes |
| 4.0 looks a second or more | 4.9 | yes |
| No failed look in the minute, and none beside the CPU's answer | `0 of them failed`; `in 25 looks of which 0 failed` | yes |
| Longest gap under 500 ms | 200 ms in the minute, 214 ms up to the CPU's answer. Both are below the 250 ms that would be noted | yes |
| Highest look 16.000 W or less, and none above 3.2 A | 13.265 W, 2.632 A; `above 3.200 A: 0` | yes |
| No look above 16 W, above 3.2 A, below 4.75 V, at 70 °C or more | `0`, `0`, `0`, `0` | yes |
| The limits table was left 0 times | `left 0 times`, in both lines | yes |
| Nowhere `outside the limits table`, `STOP,`, `not read again`, `NOTE: the sensor`, `launches are the most` | none of them | yes |
| Every `VDD_IN:` line within 16 W, 3.2 A, 70 °C and 4.75 V, none `unknown` | 224 lines once a second: 13.205 W, 2.616 A and 37.8 °C at most, 5.040 V at least; no `unknown` in the log | yes |
| `THE MATRIX PRODUCT IS RIGHT`, the same N four times, 41 more than the minute's launches | `156575 of 156575, bits equal in 156575 of 156575`; 156575 is 156534 + 41 | yes |
| `DONE` came | yes | yes |

The CPU's answer was the seven tokens, "The capital of France is Paris." The boot
firmware called it a cold start (`Boot-mode : Coldboot`). All 226 heartbeats are
there, with at most 1025 ms between two, and the fan turned at 6,221 rpm or more.
How long the board was without power before is not in the log.

### Beside that morning's boot

All measured, at `VDD_IN`. The kernel counted the looks of the minute for the first
time; for the morning only the lines told once a second exist.

| | Boot B, morning | Repeated |
|---|---|---|
| Limits of the boot, one look | 12 W, 2.4 A | 16 W, 3.2 A |
| Result against them | **not passed** | passed |
| The minute | 46.2 s, 120,000 launches | 60.0 s, 156,534 launches |
| Mean, all looks | not counted | 10.646 W |
| Mean, lines told | 10.79 W, 46 lines | 10.67 W, 60 lines |
| Lowest and highest line told | 9.77 and 13.29 W | 9.72 and 13.21 W |
| Highest look | 13.286 W, 2.632 A (of those told) | 13.265 W, 2.632 A (of all 300) |
| Lines told above 12 W and 2.4 A | 6 of 46 | 6 of 60 |
| The 20 s before the GPU is switched on, lines told | 6.58 W | 6.52 W |
| The CPU's answer, highest look | 8.332 W, 1.648 A | 8.251 W, 1.632 A |
| The watch, mean | 7.90 W | 7.84 W |
| Chip at the start, and at most | 39.5 and 41.1 °C | 32.0 and 37.8 °C |
| Weights read by the kernels | 24.95 GB/s | 24.91 GB/s |
| A token's 184 launches, in the kernels | 28,231 us | 28,273 us |
| Beside each launch | 228 us | 227 us |
| The memory in the minute, by its own choice | 2133 MHz | 2133 MHz |

- **The high looks are still there, and still a group of their own:** 54 lines told
  lie from 9.72 to 11.75 W, and six from 12.94 to 13.21 W.
- **The true number of looks above 12 W is still not known.** The kernel now counts
  against 16 W.
- The sensor was found as in the morning: configuration 0x7127, both limit registers
  0x7ff8, a bus of 100,000 Hz, 0 resets. First reading of the channels: `VDD_IN` 5.064 V,
  1.336 A, 6.765 W; `VDD_CPU_GPU_CV` 5.056 V, 0.408 A, 2.062 W; `VDD_SOC` 5.056 V,
  0.600 A, 3.033 W.

### What it does not show

- **Step 10 with this exact kernel.** Boot A ran it with the kernel before. The next
  stage that runs step 10 will show it.
- **A single failed look** between the CPU's answer and the minute, or after the
  minute, unless it fell on a line told once a second. None of those lines says so.
- **That the fall back and the stop work on the board.** No boot has needed them.
- **Power with a rate held by us.** That is T2.

## V3, stage T2: the memory held at 2133 MHz (2027-01-01)

**Tasks:** 10.4 and 10.5. Two attended cold starts, both with `10` in
`\gpu\step.txt`. The first had `t2` in `\gpu\stage.txt`; the second had no stage
file, and is there to show that nothing stayed.
**Software:** SmallAIOS at `c3136ce`, built with
`just build-kernel-uefi-rates-llm`, image SHA-256
`4bc659af4f4c644f1919b9c2e2d1b22350a87910f287108f22fedbac32b8ae41`. Both are
from the visit's sheet: the logs carry neither.
**Serial logs**, not in the repository, the source of every figure below:

| Boot | Log | SHA-256 |
|---|---|---|
| With `t2` | `2027-01-01-v3-t2-memory.log` | `729a67bf4ab65ef5f9ed00dfa04b462861c25eb3987bdaf0a463170101d68e5b` |
| The one after it | `2027-01-01-v3-followup.log` | `4c83bc3faec241190cac8d11b7b717100f6d6604a6cdecb9873042236b6a715a` |

**In short.** Stage T2 passed.

- The power controller took the one request. The memory read 2133 MHz in all 152
  readings while the floor was held, and 204 MHz 1021 ms after it was taken back.
- The module drew at most 13.064 W and 2.592 A. The limits are 16 W and 3.2 A.
- With the GPU the prompt ran at 13.01 tokens/s and the answer at 10.62. In the
  boot after it, without the floor: 10.71 and 8.41. That is 21 and 26 % more.
- **One run is one run.** Each figure is from a single boot, and the answer has only
  seven steps. No stage so far has a median of three boots.

### Did the visit pass?

| Rule | In the logs | Met |
|---|---|---|
| The looks within 16 W, 3.2 A, 4.75 V and 70 °C | 13.064 W, 2.592 A, 5.040 V and 37.1 °C at the worst; `held at 2133000000 Hz, within the limits` | yes |
| The second load not more than 3 W above the first | 13.064 W before the floor, 13.063 W with it | yes |
| Every look made | 50 in each load of 10 s; none failed in the two `power:` lines; the longest gap 205 ms | yes |
| The seven reference tokens | `[791, 6864, 315, 9822, 374, 12366, 13]`, from the CPU and from the GPU | yes |
| Equal bits in the compared passes | 169 of 169 for the first token, 7,400 of 7,400 in the second pass | yes |
| Nothing read above 2133 MHz | none of the 152 readings, and none of the 20 `clocks:` lines made meanwhile | yes, so the memory was at the target |
| `GIVEN BACK` came, by a later reading | `seen at 204000000 Hz 1021 ms after the request` | yes |
| The power controller answers after the stage | That reading, and the temperature in the 12 heartbeats after it | yes |
| No `FALL BACK`, `STOP,`, `NOT CONFIRMED` or `outside the limits table` | none in either log | yes |
| `DONE` came | in both | yes |

The `held` line of the second load says "in 100 looks". The count and the longest
gap run on from the first load, so that is 50 and 50; the highest look is that of the
one load. The owner saw the picture and the live panel stay on.

**The boot after it (task 10.5).** The coordinator of the visit notes about two
minutes without power before it. The log shows a cold start (`Boot-mode : Coldboot`)
and no stage:

| Place | GPC 0 | Memory | As V2's boot A |
|---|---|---|---|
| The GPU's step 1, after the CPU's answer | 918 MHz | 665.6 MHz | yes |
| `clocks:` lines from step 4 to the end of step 9 | 306 MHz | 204 MHz | yes |
| Step 10 | 306 MHz | 665.6 MHz | yes |
| The 120 s watch, 12 lines | 306 MHz | 204 MHz | yes |

So the floor did not outlast the power cut. All seven tokens and all 7,569 compared
products were right here as well.

### Power at the module's input

Measured at `VDD_IN`. Mean and range are of the lines told once a second; a star marks
the highest of all looks.

| Load | Lines | Mean | Lowest | Highest |
|---|---|---|---|---|
| The 20 s before the GPU is switched on | 20 | 6.47 W | 6.40 W | 6.48 W |
| The CPU's answer, with loading the model | | | | 8.210 W, 1.624 A * |
| 10 s of launches, no floor; the memory went to 2133 MHz by itself | 10 | 10.24 W | 7.97 W | 13.064 W, 2.584 A * |
| 10 s of launches with the floor | 10 | 10.66 W | 9.81 W | 13.063 W, 2.592 A * |
| Step 10, with the floor | 22 | 9.63 W | 8.66 W | 11.953 W, 2.368 A * |
| The watch: GPU on, no work, floor held | 118 | 8.46 W | 8.37 W | 8.49 W |
| After the floor | 12 | 7.81 W | 7.77 W | 7.85 W |

One line of 8.09 W lies between the last two rows: it came after the request that takes
the floor back and before the reading that showed it gone.

**What the floor costs at rest is about 0.65 W**, the difference of the last two rows.
Under load it cost nothing that shows, because the memory goes there by itself.

### Speed, with date and conditions

GPU at 306 MHz with four units, one CPU core at 1984 MHz as the boot firmware leaves
it (read in the boot with `t2` and at V1), fan at full speed, Granite 350M in BF16, 37 prompt
tokens and 7 steps. One boot for each column, all on 2027-01-01.

| Measure | V2, boot A | V3, no floor | **V3, floor 2133 MHz** |
|---|---|---|---|
| Memory in step 10 | 665.6 MHz | 665.6 MHz | **2133 MHz** |
| With the GPU: prompt | 10.75 tokens/s | 3454 ms, 10.71 tokens/s | **2843 ms, 13.01 tokens/s** |
| With the GPU: answer | 8.38 tokens/s | 832 ms, 8.41 tokens/s | **658 ms, 10.62 tokens/s** |
| CPU alone: prompt, answer | 12.40 and 6.11 tokens/s | 12.40 and 6.11 tokens/s | 12.33 and 6.05 tokens/s, before the floor |
| The timed answer in all | | 4325 ms | **3541 ms** |
| Of it in 7,520 launches | | 1816 ms, 241 us each | **1106 ms, 147 us each** |
| The CPU's work beside each launch | | 231 us | **221 us** |
| Weights read by the kernels, timed answer | 12.97 GB/s | 12.99 GB/s | **21.32 GB/s** |
| The same, one token's 184 launches | | 8.61 GB/s, the memory was still rising | **24.93 GB/s** |
| Chip, at most | 39.4 °C | 37.3 °C | 37.1 °C |

Against the plan's starting values: the timed answer read **1.66 times** B-stream
(12.86 GB/s), where about 1.9 times was expected. One token's launches read as fast as
B-case2 (24.83 GB/s). The two differ because most launches of the prompt are small, and
a small launch is mostly fixed cost; the 16 large ones of the head come only when a
token is chosen.

For Linux on the same board (llama.cpp, 15W mode, 2026-12-31): 710.21 tokens/s for the
prompt and 17.77 for the answer, medians of 5 runs of the same question. Not equal
conditions: Linux had the GPU at 612 MHz with two units and the CPU at 1420.8 MHz.

### Where the time of a GPU answer goes

"In launches" runs from the doorbell until the CPU has seen the mark, so it holds the
GPU's fixed cost too. "Beside" is the CPU's work for a launch: preparing and checking
it, three flushes, dropping cache lines, reading the results, looking at guards and
errors. "The rest" is what is left: embedding, norms, attention, activation, cache,
choice of the token, and about 40 ms outside all tokens.

The timed answer:

| Part | No floor | | Floor 2133 MHz | | Basis |
|---|---|---|---|---|---|
| In launches | 1816 ms | 42 % | **1106 ms** | 31 % | measured |
| Beside the launches | 1737 ms | 40 % | **1662 ms** | 47 % | 7,520 times the measured mean |
| The rest | 772 ms | 18 % | **773 ms** | 22 % | what is left; not measured apart |
| In all | 4325 ms | | 3541 ms | | measured |

One token, with the floor:

| Part | A prompt token | An answer token | Basis |
|---|---|---|---|
| Launches | 168 | 184 | counted |
| In launches | 24.6 ms | 28.2 ms, 30 % | the answer's from the compared token's mean (153 us), the prompt's from what is left of the 1106 ms |
| Beside them | 37.2 ms | 40.7 ms, 43 % | 221 us each, taken as the same for both |
| The rest | 15.1 ms | 25.1 ms, 27 % | what is left |
| In all | 76.8 ms | 94.0 ms | measured |
| Linux, llama.cpp | 1.4 ms | 56.3 ms | from its rates |

- **The GPU works for less than a third of the time.** For the other two thirds it
  waits for one CPU core.
- **The answer** is 37.7 ms a token behind Linux. The CPU's work beside the launches
  alone is 40.7 ms.
- **The prompt** is some 55 times behind. No clock can close that: we multiply one token
  after the other, and Linux takes many in one pass. Even with launches that cost
  nothing, the CPU's 15.1 ms a token would hold us at 66 tokens/s.

What each coming stage can win at most of this is in the change's design.md, "What each
stage can win at most, after V3".

### What this visit does not show

- **Spread.** One boot with the floor, and seven answer steps.
- **The split of the 221 us and of the rest.** That is stage S0.
- **That the fall back and the stop work on the board.** No boot has needed them.
- **How much of the 10 W is the memory's.** Channels 2 and 3 of the sensor are read once.
- **A memory rate that left 2133 MHz between two readings.** It is read once a second.
