# Granite on the bare Orin: the speed stages, visit by visit

**OpenSpec change:** `orin-llm-speed-v1`
**Model:** `ibm-granite/granite-4.0-350m`, as in `granite-orin-ga10b.md`
**Board:** Seeed reComputer J4012, Jetson Orin NX 16 GB, firmware 36.4.7. Supply 19 V 3.43 A, 65 W: the rating as the owner states it, not a measurement

Each visit gets a section: what was run, what the log shows, and whether the
visit's rules were met. Power is given only as "measured", "rated" or
"calculated". No visit so far has measured any.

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
