> **Status.** Research of 2026-12-28, kept as written. The owner has decided since; `proposal.md` has the decisions and `design.md` is the plan. Where they differ from this file, they win. The container fallback in section 4 is not part of this change.
>
> **Checked again while writing the design:**
> - The file reading this text calls "not ticked" is done, and read 712 MB undamaged on our board on 2026-12-28.
> - The GPU's identity register answered before any power request on an Orin Nano with our firmware (SLM-OS boot log). This fits UEFI's driver, which switches the GPU on and leaves it on. SLM-OS's own statement that UEFI leaves the GPU unpowered is therefore at least partly wrong. We still request power first.
> - Kernels need no `nvcc`: our Rust compiler writes PTX for this GPU, and only `ptxas` is needed. Tried on 2026-12-28; results in design decision 13.
> - SLM-OS reads the GPU fuse register without asking for the FUSE clock.

# Route to Granite on the bare Orin's GPU

**Labels.** VERIFIED means a researcher or the checker read the source, not that we measured it. INFERRED is a conclusion. JUDGEMENT is my estimate. Nothing here has run on our board. My only additions are a read of our proposal, the task list and the heat limits.

## Verdict

- The route is credible. Two public projects report GA10B compute after UEFI with no Linux and no CUDA runtime: EwokOS (Apache-2.0) and SLM-OS (MIT).
- Neither covers our exact combination. EwokOS reports the Orin NX 16GB on firmware 36.4.4. SLM-OS logs firmware 36.4.7 on an Orin Nano.
- Granite on the bare GPU by 2026-12-31 should not be promised.
- Granite on the GPU in our Linux container by then is plausible, but it needs a new GPU session, not a build flag.

## 1. Where the route could die, earliest first

| Gate | Question | If it fails |
|---|---|---|
| **G0, today, no board** | Does the owner accept NVIDIA's signed firmware at run time? | Route closed for compute. There is no firmware-free way on retail parts. |
| **G1, first GPU access** | Does the GPU answer after a BPMP power request? Are the fuses as expected and WPR1 (the firmware's protected memory) non-zero? | WPR1 = 0 with the GPU powered and the PRI ring up would be close to fatal. Only closed boot firmware sets it, and the driver only reads it. |
| **G2, the real test** | Does ACR, the signed loader, finish on the GSP core with boot ROM "pass" and mailbox 0 = 0? | Route blocked until explained. |
| **G3** | Does the signed PMU firmware start FECS and GPCCS (register 0x409280 reads 0xaf88)? | No compute. ACR alone is not enough (halt code 0x98 in both projects). |

**Go straight to G2.** Do not build the copy-engine milestone first. It needs page tables and a channel, and it does not answer the question that could stop us.

A failure at G2 or G3 does not by itself prove impossibility. If L4T runs the GPU on the same board with the same files, the fault is most likely ours. Record that Linux baseline first.

## 2. The ladder

**Rules for every step**
- One boot image runs the steps in order, up to a limit read from a text file on the USB stick. The default is 0 (no GPU). This saves the attending person from rebuilding between runs.
- Print `>>` before each group of accesses and the result after it. Every wait has a time limit.
- Ask the work gate before each launch. Heat limits: refuse at 85 C, stop at 95 C, off at 100 C, and work must end within 10 s.
- A bad access to an unpowered block can stop the board in EL3. Our kernel cannot catch that, and its own switch-off timer may not run either. The person must be ready to cut power.
- Off-board tests use a simulated register block. They prove our order, limits and error handling, not that the hardware agrees. QEMU has no GA10B.

| Step | Visible on serial | Test without hardware | Board risk | Safe stop |
|---|---|---|---|---|
| **0. Linux baseline** (board in L4T) | Linux log: GPU works, firmware hashes, clocks, GPC/TPC layout | Script dry run | Very low | Shut down normally |
| **1. Look, touch nothing.** Device-tree GPU node, whether 0x17000000 is mapped, BPMP state queries | `gpu node`, `mapped=yes/no`, clock states | Device-tree and BPMP message tests | Very low | Nothing to undo |
| **2. Power and identify (G1).** Power domain 35 on; clocks 304 and 41 at a low rate, 40 tried; read chip ID, fuses, start PRI ring, read WPR1 | `chip=17b`, `priv_sec=1`, `gpc=…`, `wpr1=…+…` | Simulator, including BPMP refusal and `0xbadf…` values | **Medium:** a wrong read can stop the board | Stop on any BPMP error before the first read. Leave the GPU powered |
| **3. Prepare engines.** Interrupts masked, bus, FB/LTC, FIFO, GR reset, netlist lists | Writes done, bad read-backs, first bad address | Netlist parser on the user's own file; order checks | Medium | Stop writing, power off the board |
| **4. ACR (G2)** | Boot ROM result, mailbox 0 and 1, time taken | Blob layout, bounds, hash refusal, simulated error codes | Medium; signed code starts writing memory | Never free the memory given to it. One retry is worth trying, then reset |
| **5. PMU, then FECS/GPCCS (G3)** | PMU log text, `INIT`, `fecs=af88` | Message and log-ring simulator, including the stall if the log is not acknowledged | Medium; a failed PMU start needs a reset | As step 4 |
| **6. Copy-engine copy** | `copy 64 KiB ok`, or fault registers | Page-table walker, channel layout and command-word tests | Medium-high: **a wrong page table can overwrite any memory** | Disable channel, preempt runlist, then power off |
| **7. Golden context, compute channel** | Context size, `channel ready` | Size and layout tests | Medium | As step 6 |
| **8. vectorAdd** | `1024/1024 correct`, time | Kernel-image parser and launch-descriptor tests; same kernel under L4T | Medium; first compute heat | As step 6, plus GR reset if preempt fails |
| **9. BF16 matrix-vector product** | Error against CPU, GB/s, temperature | Kernel checked under L4T against the CPU | Medium: heat, supply | Short launches; gate between them |
| **10. All kernels, then one Granite layer** | Pass or fail per kernel, largest difference | Same kernels and vectors under L4T | Medium | As step 9 |
| **11. Granite 350M** | Answer text, `tokens match reference` | Complete session under L4T | Medium; longer load | End at the next kernel boundary |
| **12. Speed.** Memory clock, batching, tensor cores | tok/s, only with matching tokens | Message encoding, batching limits | Higher heat and power | Drop the clock request, then stop |

**Design points that must not be lost**
- **Copy without ACR is unclear, not refuted.** EwokOS says ACR is required but shows no test without it. It is an optional experiment, not a milestone.
- **ACR retry:** "every failed ACR costs a reboot" was refuted. The known one-shot rule applies after a *successful* run. Whether a retry works after a failure is unknown.
- **Completion:** in SLM-OS a separate semaphore did not wait for launched kernels, and results could be stale. Use wait-for-idle plus a shader data-cache flush, then release.
- **Traps:** commit the graphics buffers even for compute, bring the copy engines out of reset before the first compute channel, and use subchannel 1 for compute.
- **Cache coherence is disputed.** Write explicit cache cleaning first. We have none today.
- **Decoding needs no high clock for correctness.** At 204 MHz memory the 350M ceiling is about 9 tok/s (INFERRED: 6.5 GB/s over 0.705 GB). Leave the memory clock for step 12.
- **Speed at full memory clock** is estimated at 90-130 tok/s for the 350M in BF16. Nobody has measured it. For the same Llama 1B test the two projects report about 80 and 99 tok/s, so treat all such figures as rough.

**What we must build first**
- BPMP power-domain requests and new permitted IDs. The 21-byte memory-clock message can wait until step 12.
- A mapper for the 16 MB register window. The present helper maps one page per boot, and the fan already uses it.
- UEFI file reading for the firmware (`orin-baremetal-llm-cpu-v1` task 2.2, not ticked; related uncommitted work is in the worktree).
- A new `tegra234` GPU module. The old Jetson Nano code reports success without doing the work and should not be extended.

**Corrections to the proposal**
- It need not wait for all of the CPU milestone or the operator contract. Steps 0-3 need neither, and steps 4-8 need only the file reading.
- "Copy-engine blit needs no compute firmware" must say that ACR is probably still required.
- `ptx.rs` contains no compiler, so it is not an in-house path.

## 3. Decisions for the owner

"I really want gpu" sets the direction. I do not read it as approval of any item below.

| # | Decision | Recommendation |
|---|---|---|
| 1 | Accept NVIDIA's signed, closed firmware at run time? | **Yes**, or stop here. |
| 2 | How is it supplied? | The user copies it from their own L4T package to the USB stick and we check hashes. Do not commit or ship it before legal review. |
| 3 | Accept `nvcc` at build time? | **Yes**, with our own kernel sources. Pin one version (12.6.85 is installed) and record hashes. Do not commit or distribute compiled kernels until the licence question is settled. |
| 4 | May this GPU path be used near flight control? | **No.** Both NVIDIA licences disclaim avionics; the firmware licence also makes the user indemnify NVIDIA. Record the exclusion. |
| 5 | Accept that the SMMU cannot contain the GPU? | Yes for an attended demonstration only. Later, let only an EL2 layer write GPU page tables and registers. That design is unproven. Correct `tegra-smmu-isolation-v1`, which claims the opposite. |
| 6 | Which references may be used? | NVIDIA's MIT-licensed nvgpu files first, checking each header. Take no text from its GPL files. Do not copy SLM-OS's traced setup table. EwokOS is largely derived from nvgpu, so it is not independent evidence for register values. |
| 7 | Clock and power limit? | Start at the lowest rate the BPMP accepts and stay at or below 408 MHz until step 9 is stable. Do not request 1173 MHz. Check carrier supply and cooling first. |
| 8 | Who gets the board this week? | GPU first. From the CPU milestone take only file reading, the larger heap and the on-board file check. |
| 9 | What is promised for 31 December? | The container demonstration as the target; bare-metal ACR as the stretch result. |

## 4. What can be shown by 2026-12-31

Writing code is not the limit. EwokOS's driver core is about 8,600 lines, and I could write a similar amount in well under an hour. Review, testing and debugging take much longer. The real limit is attended board runs, where many faults appear only as a timeout.

EwokOS's first public commit and first compute launch share a date. That does not show how long the work took, so it is no basis for a schedule.

| Result by 31 December | JUDGEMENT |
|---|---|
| Steps 0-1: baseline and GPU found, untouched | Very likely |
| Step 2: chip ID, fuses, WPR1 read on bare metal | Likely |
| Step 4: signed firmware accepted (G2) | About even, given several board runs |
| Step 5: compute firmware running (G3) | Less likely than not |
| Step 8: vectorAdd on bare metal | Unlikely |
| Step 11: Granite on the bare GPU | Very unlikely; do not announce it |
| Fallback: Granite 350M on the GPU, in our container on L4T | More likely than not, if started now |

### The fallback

It shows Granite on this GPU through our own Rust runtime. It still uses Linux and NVIDIA's CUDA runtime, so it does **not** show the bare-metal goal and must be labelled that way.

1. Fix the build: one missing field at `onnx-rt/src/session.rs:1275`. This has only been type-checked on x86-64.
2. Do not reuse the Gemma GPU path. It ignores the key/value cache and Granite's attention scale, so it would give wrong output without an error.
3. Write a direct Granite session over about eight kernels, including our own matrix product instead of cuBLAS.
4. Compile the kernels offline for `sm_87` and load the images. This avoids the run-time compiler, which is fixed to the wrong GPU generation (`sm_121`).
5. Widen weights to F32 at first (about 1.4 GB). Feed the prompt one token at a time.
6. Accept it only if tokens and logits match the recorded CPU reference.

Kernels, weight layout and test vectors carry over to steps 8-11. No driver code does.

**Suggested order**
- **28 Dec:** decisions 1-3; start the container session and steps 1-2 in parallel.
- **29 Dec:** in one board visit, run the Linux baseline, first container kernels and steps 1-2.
- **30 Dec:** Granite in the container; steps 3-4 on bare metal.
- **31 Dec:** repeat and record what works. Start no new risky step.

If board time is short, the container run comes before step 4.

## 5. Open unknowns and what settles them

Readings marked * need the GPU powered on first, so they are not strictly read-only.

| Unknown | Measurement |
|---|---|
| Does our board follow the published path at all? | L4T: GPU works, firmware version, hashes of the ga10b files |
| Does UEFI's device tree contain the GPU node, and are its registers mapped? | Step 1: read the tree; ask the MMU without touching the registers |
| Is the GPU powered after UEFI? **Unclear:** the UEFI code can do it, but may not run on a normal boot | Step 1: BPMP state and clock queries. These are only a hint; they were wrong for a USB block. Always request power anyway |
| GPC/TPC layout. Power files strongly suggest 1 GPC / 4 TPC, like the Nano | *Fuse 0x820c1c and TPC count 0x502608, the latter after the PRI ring starts |
| WPR1 address and size | *0x1fa81c and 0x1fa820. Expect about 0x7e0000, not exactly 8 MB. Never hard-code the address |
| Is secure mode as expected? | *Fuses 0x820434, 0x820410, 0x8205ec, 0x820684 |
| Memory and GPU clocks after UEFI (204 MHz memory was seen on a Nano) | BPMP rate queries for clocks 31, 304 and 41 |
| Highest permitted GPU rate; carrier limits | L4T: power mode, listed rates, power sensors under load; carrier data sheet |

**No read-only measurement settles these**
- **Copy without ACR:** try one copy before step 4 on a separate boot.
- **ACR retry after failure:** only learned if a run fails. Log both attempts.
- **Does the GPU see CPU caches?** After step 6, copy a deliberately uncleaned buffer and compare.
- **GPU buffers above 8 GB:** neither project shows this. Keep buffers low, then test one high buffer with the copy engine.
- **Can a hung job be stopped within our 10 s limit?** Needs a deliberate endless kernel after step 8. Until it passes, every GPU run stays attended.
- **GPU heat under our kernel:** never measured. Our long soak used one CPU core only.

**Could not be found**
- Any report for the NX 16GB with 36.4.7.
- Source for the closed boot stage that sets WPR1.
- Any speed for Granite on this GPU.
- A clear right to redistribute kernels compiled with `nvcc`.
- What Mesa's compiler can do for this chip. Its host disallows our tool, so its source was not studied.
