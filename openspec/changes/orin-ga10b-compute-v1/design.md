# Design: GPU compute on the bare Orin

## Context

See `proposal.md` for why and for the owner's decisions, `sources.md` for every constant.

**What is known**

| Fact | Evidence |
|---|---|
| The board (Orin NX 16 GB, firmware 36.4.7) runs our kernel at EL1 on UEFI's own page tables, cools itself, and refuses or stops work by temperature | Our board runs |
| The kernel reads files from the stick before leaving UEFI and checks SHA-256; 712 MB came through undamaged | Board run of 2026-12-28 |
| The same board ran L4T 36.4.7 on 2026-05-03 | `unikernel-orin-bringup-v1` task 1.4 |
| Touching a block without power or clock stops the board in EL3. Our kernel cannot catch it | SLM-OS, on boards; the same rule as for our fan |
| Inside a powered GPU, a register that does not answer reads 0xbadfxxxx | SLM-OS, on boards |
| UEFI's driver for GPU, HDA and similar blocks switches the GPU's power on, enables its clocks, pulses its reset, and leaves them on when UEFI ends | `edk2-nvidia` r36.4.0, .4, .5: `TegraControllerEnableDxe.c` |
| On an Orin Nano with firmware 36.4.7 the GPU's identity register answered before anyone asked for power | SLM-OS boot log |
| The GPU's compute front end starts only through three signed programs in turn: the loader ACR on the GSP core, then the PMU's program, which starts FECS and GPCCS. Without the PMU's program in ACR's image, ACR itself passes, and FECS later halts with 0x98 in its mailbox 6 | NVIDIA's driver; both projects, on boards |
| The GPU has no system MMU in front of it | Device tree: no `iommus` |

**What is not known**
- Whether the GPU has power on **our** board after UEFI. The driver only acts if UEFI connects it on a normal boot. The power controller's own answer is a hint at best: its interface describes "get state" as the last state *requested*, not the physical one.
- Whether signed firmware runs again after a failed try without a power cycle. We do not try it (decision 18). EwokOS saw ACR's error 0x1b when it ran twice.
- Whether ACR passes at our low clocks (memory 204 MHz, GPC 306 MHz) and writes a WPR1 above 16 GiB. NVIDIA's driver does the second on this module; no open project shows it.
- Whether the GPU sees the CPU's caches. The device tree says yes; both projects act as if not.
- Whether the GPU reaches memory above 0x280000000. Both projects ran on 8 GB boards or did not say. Our model files lie near 0x434000000.
- How warm the chip gets and how much power the board draws under GPU load. The supply gives 19 V and 2.34 A, about 44 W. The kernel cannot measure power.

## Goals / Non-Goals

**Goals:** climb the ladder below one step at a time; each step leaves evidence on serial and a board that is safe. End: Granite 350M gives its reference answer on the GPU.

**Non-Goals:** as in the proposal. No date is promised. This design does not need the Linux container path.

## The ladder

"Limit" is the longest time the step may take before the kernel stops it. Limits are our choice, set well above what the sources report and below the 10 seconds in which work must end; measured times replace them. During every wait the kernel runs the temperature check at least every 100 ms.

| Step | What it does | Shown on serial | Tested off the board | Risk on the board | Limit | Stop action |
|---|---|---|---|---|---|---|
| **0. Baseline** in L4T | A script collects facts and copies the firmware files to the stick. SmallAIOS does not run | Firmware version, checksums, driver log, GPC and TPC layout, GPU rates | Script against a recorded directory and the package | Very low | none | Shut down normally |
| **1. Look** | Reads the device tree; asks the MMU about the window; asks the power controller questions. Touches no GPU register, writes nothing | `gpu node ok`, `window: unmapped`, power, clock and memory rates | Trees with a wrong, missing and disabled node; message encoding; refusals | Very low. Uses paths already proven on this board | 100 ms per question, 2 s in all | Nothing to undo |
| **2. Power and identify** | Power on; clocks; maps the window; identity, fuses; starts the register ring; reads the layout and WPR1 | `chip 17b`, `secure 1`, `gpcs`, `tpcs`, `wpr1 start+size` | Full simulator: refusal at each request, wrong chip, 0xffffffff, 0xbadfxxxx, ring that never ends or fails | **Medium.** The first register read stops the board if power or clock is missing after all | 100 ms per request, 30 ms for the ring, 3 s in all | No further access. GPU stays powered and idle. Fan and monitor go on |
| **3. Prepare** | Checks the netlist file and the device table; bus errors; three pages for the memory unit; graphics engine reset; four register lists | Device table, page addresses, for each list whether a write was refused, times | Netlist parser with cut and altered files; every address checked against permitted blocks; order; a simulator in which refusals come late and a part in reset must not be touched | Medium. Many writes, all inside the GPU | 100 ms per wait, 1 s for the engine to become idle, 5 s in all | Before the first write: nothing to undo, the board runs on. After it: stop writing, switch the board off, also when only a write was refused (decision 17) |
| **4. Signed loader (ACR)** | Checks PMU, GSP and files; builds the firmware image in reserved memory and checks it there; flushes the path to memory twice (0x70000); runs ACR on the GSP core, **once in a boot** | Image checksum, boot ROM result, both mailboxes, times; after a failure a report of about 40 registers | Image layout and bounds against the owner's files and a second builder; each error code; each wait that never ends; GPU writes that show only after the flush | **Medium-high.** Closed code gets addresses and writes memory | Boot ROM 1 s, halt 3 s, 10 s in all (NVIDIA's driver: 100 ms each; the projects up to 10 s) | Memory is never reused; every failure switches the board off |
| **5. PMU, FECS, GPCCS** | Cache management bits and atomic mode first, which are allowed only after ACR; memory and page tables for the PMU, checked there; starts the PMU's program, **once in a boot**; reads its log in every wait; has it load the other two, starts them, asks FECS for the size of a context. Then the GPU is watched for two minutes | Log text, the PMU's first message, `signed mark 0xaf88`, FECS ready, the size of a context, clocks | A second model of PMU, FECS and GPCCS: a log that waits for its reader, registers that close, nonsense in every length and place, no answer at every point; every wait under a closing work gate | **Medium-high.** Closed code gets addresses and then runs on | 3 s per answer, 10 s in all, then 120 s of watching | Every failure switches the board off. After a pass a person cuts the power (decision 19) |
| **6. Copy** | Own page tables, checked; resets the copy engines and sets up the runlist of one of them; one channel, submitted **once in a boot**. Stage A leaves a mark, stage B copies 64 KiB between two of our buffers. Then the channel is taken off. Three questions, one boot each: low memory, source not cleaned, source above 0x280000000 | `THE COPY WORKS`, the answer of the case, times, guards intact; after a failure about 100 registers | Page tables and structures by a second reader and byte by byte; a model of runlist, channel, engine, faults and stop that panics at a wrong order; every wait without an answer; the same in QEMU with a stand-in that walks the kernel's real tables | **High.** A wrong entry lets the GPU overwrite any memory | 1 s for each stage, 10 s in all, then 120 s of watching | One try to stop the channel, the copy engine into reset, and every failure switches the board off. After a pass a person cuts the power (decision 20) |
| **7. Compute channel** | Sets up the graphics engine; five lists of the netlist file bring it into its first state; FECS saves that as the first context image; a channel with a copy of it, submitted **once in a boot** on the graphics engine's runlist. No kernel runs | `THE COMPUTE CONTEXT WORKS`: the compute class was selected and both marks are there; times; after a failure about 200 registers, with the list and the entry | Second reader for all memory; a model of engine, FECS and host that panics at a wrong order; every read with one error answer, and with none at all; the same in QEMU with a stand-in for FECS that writes the image through the kernel's real tables | **High.** 34 registers get addresses, and FECS writes 0x7d500 bytes to one of them | 2 s for each of FECS's two answers, 500 ms for an idle engine, 1 s for each mark, 10 s in all, then 120 s of watching | One try to stop the channel. The graphics engine is not put into reset, because FECS runs in it. Every failure switches the board off (decision 22) |
| **8. First kernel** | On the channel of step 7, before it is taken off: `vector_add` over 1024 numbers once, then 100 times, then `write_last` 100 times. One launch at a time, all results compared | `OUR KERNELS RUN ON THE GPU: 201 of 201`, times; after a failure the launch, its mark and first results, and the report of step 7 | Image parser with damaged files; launch descriptor by field; same kernels on the PC's GPU; a model of the shader units that decodes the descriptor itself; wrong results at each place; the same in QEMU | Medium. First GPU heat, small | 1 s for each launch, 30 s in all, then 120 s of watching | One try to stop the channel. A kernel that hangs cannot be stopped in the default mode. Every failure switches the board off (decision 23) |
| **8b. Hang on purpose** | An endless kernel, then stop it | Time until stopped, whether a kernel runs afterwards | Recovery order in the simulator | Medium. May need the power cut | 10 s | Switch the board off |
| **9. Matrix product** | On the channel of step 7, after step 8: BF16 matrix times vector, made-up numbers. `\gpu\matrix.txt` chooses, one case in a boot: 41 launches in five of Granite's shapes (case 1), the same and then 60 seconds with memory of launches used again (case 2), or weights in 675 MiB of high memory (case 3) | `THE MATRIX PRODUCT IS RIGHT: N of N`, in how many every bit is the CPU's, GB/s for each shape, the memory's rate | Same kernel and data on the PC's GPU; a model that computes from the GPU's view of memory; wrong, late and missing results; the same in QEMU with fewer rows | Medium: heat and power | 1 s for each launch; 20, 90 and 30 s in all for cases 1, 2 and 3; then 120 s of watching | One try to stop the channel. Every failure switches the board off (decisions 24 and 25) |
| **10. Granite 350M, hybrid** | The CPU answers the reference prompt. Then all 169 products of the prompt's first token, each compared; then the same answer with every product with a weight matrix on the GPU, the rest on the CPU. On the channel of step 7, after case 1 of step 9 | `THE MODEL HAS ANSWERED WITH ALL ITS MATRIX PRODUCTS ON THE GPU: N products in N launches`, what ran on the CPU, both answers, both speeds; after a failure the matrix, the launch and its place in the weights | The whole session with the kernel's stand-in on the CPU and with the kernel on the PC's GPU; the step with a made-up model on the simulated board; in QEMU the tiny Granite, with failures in the middle of a token, a wrong product and a wrong word | Medium: longest load, about 7,900 launches with those before it | 1 s for each launch, 60 s for the GPU's part, gate before each, then 120 s of watching | As step 9 (decision 26) |
| **11.** | Left out: it was Granite after one layer alone. Step 10 compares every product of a token, which is more | | | | | |
| **12. Speed** | Memory rate, GPU rate, batching, one change at a time | Tokens/s, only with matching tokens | Message encoding | Medium-high: most heat and power; the supply may cut out | As step 10 | Take the rate request back, then as step 9 |

"Switch the board off" is the kernel's existing power-off. If the kernel no longer runs, the attendant cuts the power.

**Every run is attended,** by a person who can cut the power within seconds, until a hardware watchdog covers boot and run time.

**Go or stop points**

| Gate | After | Question |
|---|---|---|
| G1 | step 2 | Does the GPU answer, is the chip as expected, is WPR1 set? WPR1 at zero would come close to ending this route: only closed boot firmware sets it |
| G2 | step 4 | Does the boot ROM say "pass", does the signed loader halt with mailbox 0 at zero, and is there no memory error? |
| G3 | step 5 | Does the PMU start FECS and GPCCS? |

A failure at G2 or G3 is most likely our fault if step 0 shows the GPU working in L4T with the same files.

## The first board visit: steps 0 to 2

1. *In L4T, about ten minutes of work.* Run the baseline script. It reads, and writes only to the stick.
2. *Boot SmallAIOS once, from the stick, with the step limit at 2.* The GPU work starts after the usual start-up, once the monitor accepts work.
3. Step 1 prints its findings. If anything is not as expected, the kernel stays at step 1.
4. A 20-second countdown: `GPU power-up in 20 s. Cut the power now to stop.`
5. Step 2, with a `>>` line on serial before each first access to a new part of the GPU. If the board stops, the last line names the culprit.
6. The result, `GPU step 2 of 2 done`, and at least two more minutes of heartbeats and temperature. Then the person switches off.

No signed firmware runs and no GPU memory access happens in this visit. The owner saw an Ubuntu login on this board during these sessions, so step 0 is taken as possible. If it does not start, the visit goes on without it: the checksums are already in `sources.md`, and steps 1 and 2 do not need it. Only the "does this GPU work at all" answer is then missing.

**Worst cases:** the board stops at a `>>` line (cut the power; nothing permanent is written anywhere); the power controller stops answering (the temperature is then unknown, work is refused after 3 s, and after 30 s the board switches itself off as if it were too hot. That is a rule of the GPU build only, from the request for GPU power on: without it, a board that was cool and whose fan turns only stops work and stays on. The person does not wait for it but cuts the power after about 5 s).

## Decisions

### 1. The limit comes from the stick, and its absence means "no GPU"
`\gpu\step.txt` holds one decimal number. Missing, empty, unreadable or larger than the image knows: 0. A build without the feature has none of this. The person at the board can go further or back without a new image.

### 2. Two locks on every register
Hardware-independent logic goes to `arch/nvidia/src/tegra234/`, behind a small trait for register access, so that all of it is tested on the PC. `arch/aarch64` holds only the glue: mapping, volatile access, cache maintenance.

- The register window exists as a value only after power and clocks were granted and the identity was read. Code without that value cannot be written to touch a register.
- Each step has a list of permitted registers and whether they may be written. Anything else is refused before the access. This is the pattern of the power controller client.

### 3. Borrow the one power controller client
The temperature monitor owns it. The GPU asks through the monitor's slot, one request at a time. New permitted requests: power domain 35 on; its state; clocks 304, 41, 236 and 40 on; rate, rounded rate and state of these and of clock 31; setting clock 41 (and 236) to at most 408 MHz until step 9 has passed. "Off", clock disable and the GPU's reset are not permitted.

The limit stays 100 ms per request: UEFI's own driver uses the same for the same request (`BPMP_RESPONSE_TIMEOUT_US`), and so does SLM-OS.

*Alternative:* a second channel. The board has one for us, and two users of it would break both.

### 4. Always request power, and never trust the answer to "is it on?"
Order for step 2: power on, clock GPUSYS on, clock FUSE on, wait 1 ms, map, read identity, read fuses, then GPC clocks for the GPCs that exist, mask interrupts, start the ring, read and check WPR1, and last read the TPC count. **Any refusal of power, GPUSYS or a GPC clock ends the step before the next register access.** The work gate is asked as for new work right before the power request, because running work may go on at temperatures where none may begin. The TPC count comes last and may stay unanswered: SLM-OS and EwokOS both read it only after they had reset the graphics engine, which is step 3 here. Only FUSE may be refused, because SLM-OS reads the same GPU fuses without asking for it.

On the first visit the GPC clock was switched on and at once set to 306 MHz, the rate at which SLM-OS idles, then read back. This is the order SLM-OS uses on our firmware. If the rate is above 408 MHz, the step ends before the ring starts. The GPUSYS and memory rates are only reported.

**Seen on the board, 2026-12-28:** the GPC clock's preset rate is 918 MHz. In this order the clock therefore runs at up to 918 MHz between two requests, before 306 MHz applies. That is the module's rated speed and the GPU was idle; the temperature did not move. Still, it is above our own limit of 408 MHz. So the order is now: set the rate, read it back, enable, read it back again. The board accepted it on the same day (step 3 visit): 306 MHz before and after the clock came on. Should another firmware refuse that one request, the kernel falls back to the old order and prints `OLD ORDER` on serial; any other failure ends the step. An exception to the limit would then have to be written down.

### 5. Leave the reset alone
UEFI's driver pulses the GPU's reset, EwokOS tries to and goes on if it is refused, SLM-OS and NVIDIA's driver do not. A reset at the wrong moment is a new way to hang; nothing shows that it is needed. If step 2 fails with a powered GPU that does not answer, this is the first thing to reconsider.

### 6. A mapper for the window
The window starts on a 2 MiB boundary and is 16 MiB long, so it takes eight 2 MiB blocks. They go into a level-2 table that must exist already, because the serial port lies in the same 1 GiB; no new table is needed. Rules, as for the one-page mapper:

- All eight entries are checked first. If all are empty, they are written with the attributes of the serial port's or fan's device page, never executable. If all already map the window as device memory, nothing is written. **Anything else, also a mixture, ends the step before any write.** If there is a table below, it is not touched.
- Only empty entries become valid. That needs no TLB maintenance; an existing entry is never changed.
- The MMU is asked about the first and last page of every block before use.

The arithmetic becomes a pure function tested on the PC; the QEMU build maps a device window the same way.

*Alternative:* map only the pages of step 2. Fewer addresses, but more tables, and later steps need the rest; the list in decision 2 already limits what can be touched.

### 7. GPU memory is its own region, with guards, and is not given back
Before leaving UEFI, and only if the limit is 3 or more, the kernel reserves one region for everything the GPU or its firmware may read or write: firmware images, page tables, channels, buffers. It lies below 0x280000000, is 2 MiB aligned, and starts at 64 MiB; Granite's weights and buffers get their own later. The heap never contains it.

- A band of 1 MiB with a known pattern at each end is checked after every step. A change means a stray write: stop, report, switch off. A clean band does not prove there was none.
- The guards are looked at in memory and not in the CPU's caches: before each look, every line of them is cleaned and invalidated. The first time this writes our pattern to memory, long before the GPU gets an address. After that the CPU never writes there, so the lines are clean, and cleaning a clean line writes nothing: a stray write of the GPU's is not covered up. There is on purpose no function that only invalidates. Each page that the GPU gets is treated the same way before it gets it.
- WPR1 must lie outside the heap, the model, the kernel and this region, or step 2 ends with an error.
- **Memory handed to signed firmware is never reused in that boot,** also after success, and above all after a timeout, when nobody knows whether the firmware still writes. The type that holds it has no way to be freed.

### 8. What the signed firmware may write
| Program | Gets from us | Writes, as far as the sources show |
|---|---|---|
| ACR on the GSP | The address of the image with PMU, FECS and GPCCS programs, their signatures and descriptors | WPR1, the protected memory boot firmware set aside. We only read its bounds. UEFI does not list it as free memory (inferred; step 2 checks it) |
| PMU | Start values, room for a crash dump and a trace, one MiB with its queues, an instance block and page tables: five pieces of our region, and the tables. The tables bound only what it does with virtual addresses; what it reaches with physical ones only its own signature vouches for | The queues, dump and trace; its log stays in its own memory; WPR1 |
| FECS, GPCCS | Nothing in step 5. Context buffers from step 7 on | Those buffers, through our page tables |

The programs are closed, so the right column is what NVIDIA's driver implies, not a guarantee. This is a reason for the exclusion in the proposal.

ACR gets its own check before it starts. The three addresses we hand over (image, copy of the PMU's descriptor, ACR's descriptor) are pieces of our region. The four loader addresses *inside* the image point into WPR1, because ACR copies the image there first. A walker that shares no value with the builder reads the finished image from memory, follows every address, and demands that each byte is what the files say, or zero. The start takes only an image that passed it.

**No retry.** An earlier version of this decision had one, to answer an open question. It was dropped: ACR is made to run once in a power cycle and NVIDIA's driver never tries again, so a second result would say more about the first try's leavings than about its cause. There is one try with a full report, then the board switches off. The right to start is a value that exists once in a boot and is used up by the start (decision 18).

### 9. GPU page tables: the only fence there is
- One builder makes every entry. It takes a type that only our region, a model file or a buffer registered as GPU memory can produce, not a bare number, and checks start and end.
- Read-only wherever the GPU only reads: weights, kernels, constants.
- An independent walker, written from the format and not from the builder, reads the finished tables before they are used and lists all memory they reach. The channel starts only if that list equals the registered buffers. It runs on the board too.
- Entries are only added while the GPU is idle, then the GPU's own table cache is invalidated with a time limit.
- The first copy uses two buffers with pattern bands around them.

**As built (task 5.1).** `page_tables.rs` writes, `page_walk.rs` reads. Step 5 is the first to use them, for the PMU. Its entries are what NVIDIA's driver writes for the same buffers: readable and writable, not privileged, in memory that the CPU's caches do not answer for. A test compares them with a table made by hand.

- The builder takes only a piece of our region, and only as a whole. A type for model files does not exist yet. For the third copy of step 6 there is one for 192 KiB of memory above 0x280000000, with guards, from UEFI and outside the region: the builder shows it to the GPU read-only and refuses anything else. One set of tables holds a piece once, so nothing that is read-only at one address can be written at another. The tables are a piece too, which the builder keeps, so the GPU cannot be given its own tables.
- Only pages of 4 KiB. 712 MB of weights then take about 1.4 MiB of tables. Larger pages can come later, if speed asks for them.
- The walker compares each page with what the builder was asked for: place, memory, rights. It judges every bit of the tables' memory, also what the GPU would pass over. So a single changed bit is always found, and none has to be argued harmless.
- One bit deserves its own line: in an entry that leads to a table, bit 0 turns the table itself into a large page, and the GPU could then write its own tables. NVIDIA's driver does not name this bit; its public manual for an earlier chip does.
- Only tables that passed give out their address, and nothing can be added to them afterwards. If a later step has to add entries, that needs a way back to the builder and a new check.
- Runlist, instance blocks and the channel's own page are named by their address in memory and go around these tables. They have a second reader of their own (decision 20).
- The invalidation of the GPU's table cache is not part of this. It came with the first step that uses tables, step 5: the window takes only the root of tables that passed the walker, and waits for room and for the end, with a limit.

### 10. Explicit cache maintenance first
The CPU cleans what the GPU will read and invalidates what it will have written, by cache line, with the barrier NVIDIA's driver needs before the doorbell. This is right whether or not the GPU sees the CPU's caches. Step 6 then tests, on purpose, one copy without cleaning, and records the answer. Step 3 uses these functions already, for the guards and the first three pages.

**The test (case 2 of step 6).** A first pattern is cleaned to memory. Between the two marks a second one is written over the source and not cleaned, and the doorbell rings at once. The target then holds, line by line, one or the other:

| Target | Answer |
|---|---|
| All lines of the first pattern | The GPU reads memory and not the caches |
| Some of each | The same. Some lines had left the caches in time |
| All lines of the second | **Not decided:** the GPU sees the caches, or they were written out in time |
| Anything else | The copy is wrong, and the step fails |

Cleaning stays, whatever the answer is.

**What this case cannot see:** a stray write of the GPU into the source itself. The CPU still holds newer lines of it, and when they are written out they cover whatever the GPU had written there. The page tables show the source read-only, and in cases 1 and 3 every byte of it is compared.

### 11. Polling, no GPU interrupts
Interrupts stay masked in the GPU and are not enabled in our interrupt controller. The graphics engine's own enable register is set by one of the register lists of step 3; the mask at the top, written in step 2, is what keeps its interrupts off. A fault then appears as a timeout, so every timeout reads and prints the fault registers of the channel, the memory unit and the graphics engine. Both projects work this way.

### 12. Firmware: 11 files, checksums in the kernel
`\gpu\firmware\` on the stick. The kernel holds name, size and SHA-256 of each file (`sources.md`), reads only those names, and uses none unless all that the step limit needs are right. The checksums are in the kernel and not beside the files, because this is about *which* program gets power over memory, not only about damage. A new firmware release needs a deliberate change here. Files are read by the code that reads model files, made general in directory and list.

`scripts/orin-gpu-firmware.sh` copies the files from an L4T directory or takes them from the owner's `.deb`, and compares the same checksums. It does not download. A CI check refuses any of these files, by name or checksum, in the repository.

### 13. Kernels in Rust, `ptxas` as the only vendor build tool
Kernels are Rust functions with the `ptx-kernel` calling convention, in a crate of their own outside the workspace. Our pinned nightly compiles them for `nvptx64-nvidia-cuda` with `target-cpu=sm_87`, building `core` itself. `ptxas` 12.6.85 assembles the PTX. Images go on the stick with a manifest that names source, tool versions, options and checksums. They are not committed or passed on: the licence has no clear grant for that.

**Tried on 2026-12-28** with nightly-2026-02-01 (PTX 7.4). The kernels were assembled for `sm_87`, and the same source built for `sm_86` was run on the build PC's GPU (RTX A2000, same generation). Nothing has run on the Orin.

| Need | Result |
|---|---|
| Thread and block numbers, barrier | In Rust's `core::arch::nvptx` |
| Shared memory | Works, but Rust has no type for it. Declared with `global_asm!`, accessed with a few lines of `asm!`. An ordinary pointer also assembles, but gives slower general-purpose accesses |
| Widening BF16 | Plain Rust: shift the 16 bits up |
| Fused multiply-add | One line of `asm!` |
| Matrix times vector in BF16, 200 by 1000, summed through shared memory | Right within 0.00004 for blocks of 1, 64 and 256 threads |
| Tensor cores (BF16 in, F32 out) | Work through `asm!`; a one-block test gave the exact result. Only step 12 needs them |
| Same source, same image | Two clean builds gave identical PTX, and it assembled to the same bytes |
| Not tried | Speed; more than one tensor block; cache control and atomics |

So "in Rust" means Rust with small assembly wrappers, kept in one module, on unstable compiler features. That is why the compiler version is pinned.

**Known weakness: barriers.** The compiler must not move or copy a barrier. LLVM needs functions that contain one to be marked "convergent"; the barrier itself is marked, but our compiler does not mark the kernel around it. The test kernels came out right, but that is no guarantee. Rules:
- A barrier stands only directly in a kernel or an always-inlined wrapper, never under a condition or in a loop whose length differs between threads.
- The build compares the number of barriers in the PTX with the number declared for each kernel, and refuses PTX with a call to another function, such as a panic.
- Every kernel with a barrier is tested with several block sizes against the CPU.
- A kernel that cannot meet these rules is written with `nvcc`, on its own.

The build enforces the first two in the PTX, and more strictly: every way through a kernel passes each barrier exactly once, so no barrier stands in any loop. The third needs care: with its barrier removed, the dot product over shared memory still gave right results on the PC (2026-12-29). `pass_on`, where each thread needs the value of a slower one, was then wrong in 60 of 60 runs with blocks of 64 threads and more. It is the kernel that shows whether a barrier works, on the board too.

**Tests before the board:** the same source built for `sm_86` runs on the build PC's GPU, through the driver installed there. This checks the arithmetic, not our bare-metal launch, and not the `sm_87` machine code.

Our image parser accepts exactly the container version `ptxas` 12.6 writes; Rust and `nvcc` kernels share it, since both go through the same assembler. Anything unknown is refused. The launch descriptor is written from NVIDIA's published class headers.

*Alternatives:*
- `nvcc` from the start: the well-trodden way, but C++ source that the pure-Rust goal would throw away.
- NVIDIA's CUDA Rust (`github.com/NVIDIA/cuda-rust`, Apache-2.0, "early-stage research"): needs its own compiler version, and its runtime needs the CUDA driver, so it is no driver for a bare board. Its kernel code may inform ours.
- An open assembler instead of `ptxas`: a later goal, see the proposal.

### 14. "Finished" means the kernel ended and its results are in memory
In SLM-OS a report written by a separate method did not wait for running kernels, and results could be old. After each launch: wait for idle, write back the shader's data caches, then report, then the CPU invalidates its own caches. A test kernel that runs long and writes last checks this order in step 8.

**As built**, on the PC and in QEMU: the launch's list of commands is descriptor and start (0x2b4, 0x2c0 = 3), wait for idle (0x110), write back and drop the shader's data caches (0x21c = 0x14), report (0x158 to 0x168). Then the CPU waits for the mark, flushes memory, cache and memory again, and drops its copies of the results. A second reader refuses every other order of the commands, and the memory for the next launch comes back only after the last of these. In step 8 `vector_run.rs` does the CPU's half on the real registers: it looks for the mark every 100 µs, for at most 1 s, and at the engine's events every tenth time.

### 15. Heat, current and the work gate
Every launch holds a `Work` and asks at its boundary. No launch is planned to take over 1 second, and none is started while another runs. If one passes its limit, the channel is stopped; if that does not work within 10 seconds of the order to stop, the board is switched off by the existing rule. Until step 8b shows that a hung kernel can be stopped, runs stay short.

Rates: at most 408 MHz until step 9 has run without trouble (this covers the GPC clocks only: the system part of the GPU runs at its preset, 918 MHz as seen on our board), then up to the module's rating of 918 MHz one step at a time. Never the 1173 MHz of the "Super" mode. The memory rate stays as UEFI leaves it until step 12; its request needs a 21-byte message our client cannot send yet.

**Power.** The supply gives about 44 W for module, carrier board, fan and stick together. SLM-OS measured 29 to 31 W at the wall while decoding on an Orin Nano, with the GPU near 1 GHz and the memory at full rate. An NX draws more with its CPU cores busy, and nobody reports a figure for our case. Therefore, from step 9 on:

- The plan is to stay at or below 35 W at the supply, about 80 % of its rating. This margin is our choice.
- Only one CPU core works while the GPU does.
- Up to 408 MHz with UEFI's memory rate, no measurement is required before the run. **Above either, the power of the same load is measured first:** with a meter at the supply, or with the module's sensors in L4T plus an allowance for the rest of the board.
- One rate is raised per run, never both, and load starts with a short burst.
- If the board resets or goes dark under load, take the supply as the first suspect and go back one stage.

### 16. Granite's numbers are checked against the CPU
Each kernel gets the same vectors as the CPU one. The GPU adds in another order, so the logits get a stated tolerance and the tokens must be equal to the recorded reference. Weights stay where the loader put them if step 6 shows the GPU can reach that memory; otherwise they are loaded lower.

### 17. Step 3 does the least that could work, and never guesses on
**What it does.** Nine single writes to seven registers, then 582 writes from four lists of the netlist file. It starts no program on the GPU. It gives the GPU three addresses, each a page of our region, through a type that only the region can make.

**Two halves.** Everything that can be checked is checked before the first write: the whole netlist file, the device table with the reset number of the graphics engine, the engine's clock, and that every register we need answers. A failure there leaves the board running, because nothing was changed. **From the first write on, every failure switches the board off,** also refused writes, a closed work gate and a step that takes too long. Only a power cycle gives the GPU a known state. The reason and all findings are printed and sent first. A crash of the kernel itself counts, too: after the first change, a panic or an exception ends in switching off, also when the fan runs, and until the end of that boot.

**The reset.** While the engine or its GPC is held in reset, only the three registers of the reset are touched. A line on serial takes about 27 ms and NVIDIA holds the GPC for 20 µs, so the reset has one line before it and none within.

**Refused writes.** Writes to the GPU are posted: nobody waits for them, and a refusal shows only as a flag in the register ring, one for each part of the GPU. The flags stay until they are acknowledged and do not count. So after the reset and after each list the kernel reads two fences, which wait for all writes before them, then the flags. It prints which address was refused, acknowledges, and makes sure the flags are clear. Serial says `refused: yes` or `no` for each list, never a number. If a flag cannot be cleared, later refusals could not be seen, and the step fails. A fault of the ring itself after a list ends the step at once, because then no write is sure to arrive. Right after the reset it is only told and cleared, because the GPC's end of the ring was in that reset and nobody knows what it leaves; the end of the step then says `NOT A CLEAN PASS`. That refusals show there is inferred from NVIDIA's error handler.

**The lists.** NVIDIA's headers name at least 40 of the 429 registers in them. What pins the lists is the checksum of the file. The permitted blocks are a second fence, and the registers that NVIDIA's header names as holding a memory address are refused whatever the blocks say (`sources.md`).

**If step 4 fails,** what no passing run of others covers comes first, in this order, with one change per run: our low clocks (memory 204 MHz, GPC 306 MHz), WPR1 above 16 GiB, the image, and what earlier software left (a real cold start rules that out). After ACR's error 0x1b, a register it could not reach, the PMU comes first. Only then the table.

**Left out.** NVIDIA does these before ACR or beside it, or one of the projects does, and we do not. The first three and FIFO are weak suspects for step 4. Its report prints the registers that show the first three:

| Left out | Why |
|---|---|
| Cache set-up, 0x17e39c bits 7 and 29, and the cache's interrupt enables | NVIDIA says the cache set-up must come before ACR. Both projects pass without it |
| Performance monitor, stays in reset | NVIDIA takes it out |
| 0xcc8c, a time stamp setting | Not needed as far as we know |
| Clock gating of the GSP: 0x110134, 0x110674, 0x110e28, 0x11083c | NVIDIA writes them right after the reset of the GSP, so inside step 4. SLM-OS passes ACR before it writes them. The same goes for the clock gating of other units |
| Channel unit (FIFO) and runlists | NVIDIA sets them up before ACR; nothing says that ACR needs them. Step 6 sets up the one runlist that it uses |
| Runlist + 0x300 and + 0x28 | Step 6 writes them |
| Engine clock control set to "run" | We only look at it. If the graphics engine's clock is stopped, step 3 ends before its first write |
| 0x400160, routing of interrupts | We use none |
| BAR2 | Step 6 uses it, for the method buffer |
| Reset number 1 | Nothing of ours uses it |

**The first thing to add if step 5 fails at FECS or GPCCS** (a failure of the PMU has other causes, decision 19): a comparison that reads back the 423 registers that the lists write exactly once, and prints for each list how many differ and which entries. It was planned as the end of step 3 and is not written: some registers will differ on a good chip, so a difference alone decides nothing. There is a reference for it: NVIDIA's MIT file `os/posix/mock-registers.c` holds a GA10B's graphics registers after set-up (how it was taken is not said). There 390 of the 429 registers hold the last value that the lists write, and 39 differ. The comparison should print which differ on our board beside those 39. The reference stays outside the repository; only positions are compared.

*Alternative for failures:* let the board run on when writes were refused but the engine is idle. It would spare a boot. But the state would be known only as far as our own reading goes.

### 18. Step 4 starts ACR once, and believes only what it can prove
**Once.** The region hands out one value that permits the start, and the start consumes it. The region exists once in a boot, so no path, not even running the steps again, can start the core twice. NVIDIA's driver has the same rule by not trying again.

**The PMU must be awake, and we do not wake it.** ACR reaches into the PMU. NVIDIA's driver writes nothing to the PMU before ACR on this path, and does not say that it relies on it being out of reset (`sources.md`, "The PMU before ACR"). So step 4 reads its reset and state first. If it is in reset or silent, ACR is not started, and the failure says so. Adding a write to the PMU would then be a decision of its own.

**Is the PMU's program running after a pass?** The sources disagree (`sources.md`, "The PMU after ACR"). So after ACR has halted the kernel reads the PMU's core, boot ROM result and state again and prints them. If core or boot ROM result differs from before the start (the state does on every run: ACR has its memories cleared), serial says `THE PMU IS NOT AS BEFORE`. That is no failure, but then closed code may be running that nobody has given its arguments, and guards and image are not looked at again. *Until the owner decides otherwise,* the person at the board cuts the power right after `done` in that case, and does not let it run on.

**Seen on the board, 2026-12-29:** ACR does not start it. The core stayed halted and the boot ROM without a result; only the state's bit 12, "memories being cleared", went away. Bit 12 alone is therefore no sign of a running program, and the note looks at the core and the boot ROM's result only. So after a passed step 4 with the limit at 4 the board runs on as before.

**Not after an unclean step 3.** Step 3 passes over a ring fault that the reset may have left, and says `NOT A CLEAN PASS`. Somebody has to look at that before closed code runs, and within one boot nobody can. So step 4 changes nothing, prints its report, and the board switches off.

**An error answer is never a result.** While a core runs or is locked, its registers may read 0xbadfxxxx, whose last bits can look like "passed" or "halted". The wait counts such answers as "not yet", never looks at a bit of them, and prints how many there were. It looks once more after its limit and calls that value late. A failure word that was there before the start is believed only at the limit; a pass that was there before the start ends the step.

**Refused writes come before curiosity.** Between the first mailbox write and the look at the error flags only the mailboxes and the data pointer are read, which prove a write. A refused read would look like a refused write. If any write was refused, ACR is not started. After the halt or the end of a wait the flags and the refused address are printed before anything else is read, for the same reason: they are the best trace of what ACR could not reach.

**A pass** is: boot ROM passed, core halted, mailbox 0 at zero, no memory error of the GSP, no new bit in the PMU's bus error register, known or not, no fault of the ring, the GPU's cache written back, guards unchanged, and the 4 MiB behind our image still zero. The zeros behind the image and the two descriptors, up to the end of their pages, count as such memory, too. If our copy of the image itself changed, that is a finding, not a failure: ACR may write its states back. The states are compared apart from the rest and each piece by itself, so that one change does not hide another.

**What the GPU wrote may still be in its cache.** So after every start, also after a failure or a timeout, come 0x70000, 0x70010 and 0x70000, NVIDIA's order, then the CPU's clean and invalidate, and only then the look at guards and image. If a flush does not finish, serial says `guards and image NOT KNOWN`, and that is no pass.

**The report** after a failure has no reason that skips it: also a closed work gate, the end of the time, a flush that does not finish, or a stray write found after a good result. It only reads. The registers we know best come first and those never read on this board last, each with its own line, and all is sent after each group. Between the groups and in the check of the image the temperature monitor gets its turn; if that one switches the board off, it wins.

**The end.** Every failure switches the board off. If it stays on, closed code may still be running with addresses of ours: the power must be cut at once, and the last line on serial says so. The next visit needs a real cold start, also after a passed step 4.

*What a pass does not prove:* that PMU, FECS and GPCCS run. The PMU's own boot ROM in step 5 is the first proof of that. The CPU never reads WPR1.

### 19. Step 5 starts three closed programs, and only a power cut ends them
**Which.** NVIDIA's signed programs for the PMU, FECS and GPCCS, from the owner's own L4T copy and unmodified, as NVIDIA's open driver runs them. ACR put them into the protected memory in step 4 and checked their signatures. We start the PMU, the PMU loads the other two when told to, and we start those.

**Why the PMU at all.** It is there to manage power, which we do not want. But in this firmware it is also the only way to load FECS and GPCCS: both projects that tried without it saw FECS stop with 0x98.

**Two commands, and no more.** "Set region" and "load". They are the two values of a type, and nothing else can be sent. The PMU is never told anything about power gating, clocks or load sampling, and the program does such things only on request. That it does not is checked, not assumed: the kernel compares the GPC clock before, after and during the watch, and above 408 MHz the step fails. The power controller tells the rate it has set; a change behind its back would not show there.

**Once.** Like ACR, the PMU's start consumes a value that the region hands out once in a boot. Nobody knows a clean way to stop the program, so there is no second try and no warm restart after it.

**Its log comes first.** The program writes text into a ring in its own memory and *stops until somebody has read it*, long before the ring is full. A kernel that only waits for the first message waits for ever, and that looks like a dead PMU. So every wait of this step serves the log. Text is copied and acknowledged at once and printed later, one line per round, because a line takes 27 ms on serial. A line ends with a zero byte; if the ring gets nearly full without one, it is acknowledged all the same.

**A closed PMU is not asked.** While it starts and while it works on a command, the PMU closes its registers: an access is refused, reads 0xbadfxxxx and leaves a bus error flag. So each round looks at the one register that says so, and touches others only if it is open. The PMU can still close between the look and the access. That costs one round and nothing else: what was already taken from the PMU is kept, and a command that was not sent yet waits until it is open again, 3 seconds at most. Then, and only if our own access got an error answer, exactly that one flag is told and cleared. Any other flag ends the step. The refused address is not judged: NVIDIA's driver says that it may be wrong for this kind of error.

**Its error interrupts are looked at in every round** in which it is open, although we use no interrupt: a new one fails the step at once, and so does any new bit in its bus error register.

**The TPCs' numbers come between the first message and the first command,** as in both references. FECS reads them when it starts. The order follows from the two PES of the GPC; a GPC with another layout than two PES with two TPCs each ends the step before anything is written.

**Memory.** One builder, and a walker that shares no value with it and reads the finished memory: every byte of start values, instance block and tables is what the documents say, or zero, and the tables lead to exactly two pieces, the surface with the queues, and the trace. The program gets three more by their address in memory, without page tables: start values, crash dump and instance block. The mailboxes and the start take only what the walker passed. Afterwards the parts that the program has no business in are looked at again, with the guards and the 4 MiB behind.

**A pass** is: the boot ROM accepts the program; the PMU opens; its first message has the right form; both commands are taken, answered, and their result, which the program writes into the command itself, is zero; FECS says that it is ready; FECS then answers a question, the size of a context, with a number that makes sense; no error flag, no new error of the PMU's, clocks as before, guards and our memory unchanged. FECS's "ready" alone would not do: it says that a program started, not that it answers.

**The watch.** The programs go on after the step. So the kernel looks after them for 120 more seconds: the log, clocks, cores, error bits and guards, and all the memory once more at the end. Then a line on serial says that the power has to be cut, once every ten seconds, and the board stays cooled until somebody does it. The kernel does nothing else any more. If the chip gets too hot then, or nobody knows its temperature, the board switches itself off at once and gives that as the reason.

*The PMU must be seen.* Its errors, its log and a halted core show only while it is open. If no round finds it open for 3 seconds, the watch fails, and it ends only with a round that did. On the board the program stayed open through two idle minutes: no round of the watch reported it closed.

*The memory* is looked at every ten seconds, guards and the 4 MiB behind, each time after the three flushes. Without them a stray write could stay in the GPU's cache until the end of the watch.

*FECS and GPCCS* are read once a second: core, the graphics engine's interrupts, and FECS's ready and error words. Nobody has seen on this board what is normal there. So the values are printed at the start and at the end, a change is a loud note and no failure, and a register that gives an error answer is told, its flag cleared, and not asked again.

**The first run on the board,** 2026-12-29, image `9f687abf…`: the PMU's boot ROM passed after 1.7 ms, INIT came with status 0, both commands were answered, FECS was ready after 1.0 ms and said 0x7d500 bytes. Then the step failed, by a mistake of ours: the last look at the PMU also read its "access outside" registers, 0x10a168 and 0x10a16c. They never answer on this board, and an error answer counted as "closed", so the 3 seconds ran out. The report shows an open PMU that had not halted (state 0x18733, core 0x80), FECS and GPCCS both with core 0x60, no graphics interrupts, no strays, 33 °C. Now nothing reads these registers, nor those of FECS and GPCCS, and a wait that runs out names the last register that gave an error answer.

**The second run passed,** 2026-12-29, image `eda28562…`, commit b341941, from a cold start. PMU boot ROM 0x3 after 1713 us, state 0x18733; first message after 127 us, status 0; "set region" answered after 2386 us and "load" after 1017 us; FECS ready after 1024 us, context size 0x7d500 after 5078 us; PMU memory errors 0x0. GPC 0 has PES 0x3 with TPCs 0x5 and 0xa; the TPCs are at the places 3, 1, 2, 0. FECS's signed mark was 0xaf88 0xaf88 0x8000ab8f 0x8000abcf before its start (both runs) and the same in the first run's report after it. In the 120 s of the watch: FECS and GPCCS cores 0x60 at start and end, no change told, no graphics interrupts, clocks 306, 918 and 204 MHz, guards and the 4 MiB behind unchanged in all twelve looks. At most 37.2 °C in the watch. The kernel then asked for the power cut nine times over about 80 seconds, with heartbeats as always and at most 38.0 °C, until the owner cut the power at 224 s of uptime.

**A failure** gives the reason, how far the step came, and a report by reads only, one group after the other: flags and refused address, the PMU as long as it is open, the rest of its log, FECS and GPCCS once the commands had begun, memory faults, and what the program wrote into its dump. Then the board switches itself off. Every try costs a cold start, so the report is long.

**If it fails,** one change per run, by what was seen:

| Seen | First suspect |
|---|---|
| Boot ROM fails or never ends | what ACR left. NVIDIA writes the PMU's clock gating before its start (0x10a134, 0x10aa74, 0x10ae74, 0x10aa70), and we do not |
| Boot ROM passed, stays closed, or a memory fault | start values and tables; then the kind of memory of the instance block |
| Open, its log read, no first message | the same |
| First message, command not taken | our reading of the log |
| Command taken, result not zero | the command's content or the protected memory's bounds |
| FECS says 0x98 | the PMU has not loaded all of it |
| FECS says nothing | order, TPC numbers, the register lists of step 3 (decision 17) |

*What no kernel can fence:* the programs run with the rights that their signature gives them, as under Linux. This is the first step after which that goes on until the power is off.

### 20. Step 6 makes one copy, with nothing but our own addresses

**On the board,** 2026-12-29, image `f39c4766…`, commit 53d2715d, launch form 1, three cold starts, each passed at the first try:

| Case | Mark A | Mark B | Stop | Result |
|---|---|---|---|---|
| 1, low memory | 103 us | 103 us | 7 us | all 65536 bytes right |
| 2, source not cleaned | 103 us | 102 us | 7 us | all right, so **not decided**: the GPU sees the CPU's caches, or they were written out in time. Cleaning stays |
| 3, source at 0x45df55000 and up | 103 us | 102 us | 6 us | all right: the GPU reads above 0x280000000 |

Copy engine 2 was taken, on the runlist at 0xc00400 with its channel table at 0xc22000. The guards and the 4 MiB behind were unchanged in every look, the 120 s of each watch were quiet, and it was 38.3 °C at most. In case 3 the probe of decision 21 followed: all 140 registers answered. Several "error words" are not zero when all is well (0x404000, 0x404490, 0x404600, 0x405840, 0x405a14, 0x406018 and 0x408030 read 0x80000000, 0x4041b0 reads 0x00200000), so no rule may demand zero there.
**The engine.** A copy engine from instance 2 on, with a runlist of its own, chosen from the device table. The two others share the graphics engine's runlist and would need FECS. All copy engines go through reset together, as NVIDIA does; the graphics engine's bit stays, and the code cannot write a value without it.

**The channel** is not privileged, and its commands hold only virtual addresses, so the page tables of decision 9 are the fence. Five things are named to the chip by their address in memory all the same: the runlist, the instance block, the channel's own page, BAR2's instance block, and the page tables themselves. A second reader (`channel_walk.rs`) looks at every word of them where it lies in memory, decodes the commands, and states the format in decimal without the builder's constants. Only what it returns can be given to the chip. The source can only be read by the GPU.

**Two stages.** Stage A only leaves a mark in memory, stage B copies and leaves another. So "the channel does not work" and "the copy does not work" are two results. A mark alone is no pass. The target is compared at once after mark B, and again after the channel was taken off and the GPU's cache was written to memory: every byte of target and bands, and every structure that the chip should not write.

**Once.** The region gives the right to submit a channel one time in a boot. No failure leads to a second doorbell. After a failure: report first, by reads only; then one try to stop the channel (runlist off, channel disabled, preempt of the whole runlist, events cleared, the engine held); and always the copy engine back into reset, whether or not the channel let go; then the board goes off.

**What decides, and what only tells more.** The first run of step 5 failed on registers that never answer. So the step has two ways to read. A register that it needs must answer. Any other one that gives an error answer is told once, its error flag is cleared, and it is not asked again: number and parts of the copy engines, their options, events, errors and binding, the second PBDMA, gating, limits, and the state of memory faults.

- **What we write and then read back** belongs to the second kind, with one exception: the runlist's permits, write-back and events, the events of the PBDMA, the engine's options, and 0x1714 for BAR2. Reading back proves nothing if there is no answer. Such a register is written all the same, event registers with all ones, and the marks and the comparison decide. A wrong value that does come back still ends the step. The exception is the runlist's address (0xc00880, 0xc00884): the GPU follows it, so it must read back right before the submit.
- **In a wait** an error answer means "not yet". If a good one follows, the register and the number of error answers are told and the flag is cleared. Otherwise the flag would end the step a moment later, without a name.
- **Before anything that may clear a flag** the flags are looked at, so that a refused write is never taken for a silent register.
- **Bits that the chip works out itself** (a channel is busy or on its engine; the PBDMAs' events in the runlist's) get 1 ms to follow. NVIDIA's driver does not say how fast they are.
- **An event of the runlist's second PBDMA** is a note. That PBDMA gets nothing of ours, and we do not write to it. If the runlist did put our channel there and it failed, no mark would come, and the report shows both.
- **After a pass** two registers are looked at that may hold an error without an event: the runlist's state (bit 13) and the copy engine's launch error. That is a loud note and no failure. A fault that the channel itself reports before it is cleared is a failure.

Two tests hold this down. One gives each read of the step an error answer in turn. The other makes each register silent for good and has the list of those that may end the step.

**Where the channels are.** The runlist says it itself. That the tables follow each other every 0x2000 bytes is our conclusion. So any place in the space from 0xc20000 to 0xca0000 is taken that is aligned to a table's size and is not the table of the graphics engine's runlist, which is read for this. One behind the first four is told. The only register used there is the one of channel 1.

**No time between "into reset" and "out of it".** NVIDIA's driver for this chip writes, reads until the value is there, and writes the next, for all copy engines together (`ga10b_mc_enable_engine`, `nvgpu_mc_reset_devtype`). It has no other wait before or after. Its 500 µs for copy engines are in the code for older chips. Ours does the same.

**From when on there is something to stop.** The GPU knows nothing of the channel before the write to 0xc00888. If the runlist's address does not read back right, there is a report and no stop. From that write on every failure has one.

**What the person chooses.** `\gpu\copy.txt` says 1, 2 or 3 for the case (decisions 9 and 10), `\gpu\launch.txt` says 1 or 2 for the form of the command. Without the files both are 1. Anything else in one of them, or no high memory for case 3, lowers the step limit to 5, and serial says why: a case other than the one that was meant would cost a visit.

**Not seen on any board.** Each value has a source, and no source has them all together. NVIDIA's driver uses 0x3185 on a privileged channel with addresses of memory. SLM-OS has the channel and never copied. EwokOS's copy ran on an Orin Nano and differs from ours in this, in the order in which we would take the differences back, one in a run:

| # | EwokOS's copy | Ours | To take it back |
|---|---|---|---|
| 1 | Launch 0x18e: not pipelined, the engine's own semaphore says "done" | 0x185, and the host's semaphore after "engine idle", as NVIDIA does for all other work | **`launch.txt` = 2.** Built, checked by the second reader, tested. No new code |
| 2 | Runlist gating written: + 0x54 := 0, + 0x50 := 0x4042 | only printed | two writes on the list of step 6 |
| 3 | Interrupts of the copy engine enabled and sent to the CPU; options set for all copy engines | none enabled; options for ours only | a decision: today no step enables an interrupt |
| 4 | Runlists of graphics and of all copy engines set up | only the one we use | a few writes |
| 5 | No table of subcontexts; channel and group 0 | table as NVIDIA writes it; channel and group 1 | builder and second reader |
| 6 | Copy in one go | a mark first, then the copy, so two doorbells | the step's order |
| 7 | Ring, commands and source may be written by the GPU | read-only | not without a new decision |
| 8 | **Privileged channel:** instance block words 57 with 0x20 and 61 with 0x1100 | 0 and 0x1000 | **last, and a decision of its own.** Such a channel can use addresses of memory and go around the page tables |

Around it: EwokOS's PMU and FECS did not work then, and ours do; its rates differ; and its board is another module.

What a failure points to first is in the visit sheet. A failure of stage A does not come from row 1: it uses no copy command.

**Method buffer.** An engine that has a fault keeps its commands there. BAR2 exists for nothing else. The second reader wants it zero before the submit. Afterwards the chip may have written there, also in a good run: that is a note. A first word other than 0 (it counts saved commands), or a change in the page before or behind it, is a failure.

**Memory faults** count in all three forms: a recorded one, a dropped one (bits 0 to 7 of 0x100e60), and errors of the fault buffers. We have set up no such buffer, so a dropped one may be all there is. What stood there before the step is cleared and told; what cannot be cleared counts as old.

**Where the code differs from the plan that was reviewed**

| Plan | Code |
|---|---|
| Method buffer of four pages | and one page before and behind it that must not change |
| 0x104028 must answer | an error answer is told, and the buffer stays as large as it is. 0, or more than 9 parts, ends the step |
| An unanswered event register ends the step | is told; the marks and the comparison decide |
| Waits for the memory unit 10 ms, and late is a failure | the 50 ms of step 5, and `LATE` is printed |
| Events of both PBDMAs in the runlist's events are errors | only those of the first, which is ours |
| The channel's table is one of four | any of 64 places, but not the graphics engine's |
| The number of entries read must be 2 | another number is a note: the manual says that it may lag behind |
| A changed word in the channel's page is a failure | in its first 512 bytes a note, behind them a failure |
| Launch form: a change of the image | chosen by a file |

*Alternative:* the graphics engine's runlist, which step 7 needs anyway. It would mix the first channel with FECS and a context image.

### 21. A probe after step 6 asks which registers of step 7 answer

Our first run of step 5 failed only because a pass depended on registers that never answer on this board. Step 7 will need about a hundred that nobody has read here. So after step 6 has passed and was watched, and before the line that asks to cut the power, the kernel can read each of them once: 140 reads in nine groups, those that a pass of step 7 needs first and the doubtful ones last. The list is in `sources.md`.

- **Off by default.** `\gpu\probe.txt` = 1 asks for it. Unlike the two files of decision 20, a wrong content does not lower the step limit: it means no probe, with a note. The probe is no reason to do without the copy.
- **It cannot turn the pass into a failure.** An error answer is told. Flags that stay, a fault of the ring, something wrong with the PMU, or 20 s end the probe with a note, and the request for the power cut follows. Only what would also end the wait after it, such as a chip that is too hot, switches the board off, and that wait does it.
- **It only reads.** It has a list of its own. The runlist, PBDMA and channel of the graphics engine come from the device table and from the runlist, and the window permits them only for reading. The only writes are those that clear error flags and those that serve the PMU.
- **Eight registers at a time.** The line before them names each. Then come the reads, the flags, and the values, one on a line, with a look at the temperature and the PMU before each.
- **No read with a known side effect.** None had to be left out for that. The registers that never answered in that run (0x10a168 and five others) are never read.
- An answer in the idle state after step 6 does not promise one in step 7, which asks again.

### 22. Step 7 makes the first context apart from the channel, and copies it

**As built,** on the PC and in QEMU; not on a board yet. First the memory (task 6.1): `context.rs` writes it, `context_walk.rs` reads it back and gives out the addresses.

- **A context of its own for the first image.** FECS saves it in an address space without ring, commands or marks. The channel gets a copy, in which 16 words of the head are changed. The channel's tables never show the first image.
- **Two sets of tables, the same addresses.** Header, patches and image exist twice, the engine's own buffers once. So the 34 values with addresses and sizes are the same in the registers, in both lists of patches and in both images. NVIDIA's driver does not rely on that; that it works follows from its code and was not seen anywhere.
- **The 34 values come from the page tables and the layout,** not from a list with numbers. The second reader works them out again, with numbers of its own.
- **Only our layout is accepted:** PES mask 3 with the TPC masks 0x5 and 0xa, and the places that step 5 worked out from them. For any other there is no second source for the values.
- **Buffers not cached by the GPU, and privileged.** A kernel gone wrong cannot reach them. Each ran alone on other boards, the two together did not.
- **The access map is zero:** no register may be written from a command list.
- **An image counts only with all five marks that FECS writes.** Nothing else shows that it saved.
- **Nothing is mapped at 0xfe000000 to 0xffffffff,** where a kernel finds its shared and its own memory. `Tables::map` refuses it.
- **A register with a buffer's address may be in the file's list for this step only with 0.** There are twelve. Eleven get their values from the 34 writes afterwards. The twelfth, 0x4181dc, is the size of a buffer for graphics that we do not have, and stays 0. The block of the GPC's memory unit, 0x418880 to 0x4188bf, stays closed; the rest of 0x4188xx does not, because the real list needs it.

Before each visit the check of the lists runs on the PC with the owner's file (`the_real_lists_are_accepted_for_step_7`). It prints numbers of entries only. 2026-12-29: accepted.

Then the registers (task 6.1a): `compute.rs` has the step, `first_context.rs` all up to the channel, and `channel_run.rs` what steps 6 and 7 share, from the look at the runlist to the stop.

- **It follows only the usual copy.** Step 7 begins with a passed step 6 whose channel is off. With case 2 or 3 the step limit falls to 6, with a note; the launch form may be either. The probe of decision 21 is left out when step 7 follows, because it would read the same registers right before.
- **Asked first.** Every register that the step writes and that can be read is read before the first write, in this boot. That they answered to the probe after step 6 is no promise. One that must answer is asked for up to 1 ms. One that only tells more ends nothing.
- **An error answer in a wait means "not yet".** The register is named, its flag is cleared, and the wait goes on. A register that never answers in a wait ends the step at the limit, not before.
- **Error words are judged by what is new.** On our board seven of them read 0x80000000 when all is well, and 0x4041b0 read 0x00200000 in the probe and 0 in the run after it. NVIDIA's headers call bit 31 of 0x404000 its enable. So eight words are read right before the submit, and only a bit that comes after that, and is no enable, takes the pass away. Those are 0x400108, 0x404000, 0x407020, 0x502c90 and 0x504508 of each TPC. A word that has not answered is left out and counted in the last line. The others are printed in the report.
- **The interrupts tell too little.** The plan took them all for disabled. But 0x40013c reads 0x007901d3 after step 5: somebody else has enabled some, most likely FECS's program. The two registers for exceptions, 0x400130 and 0x400138, do read 0, so we take it that an error of a unit raises nothing in 0x400100. Hence the look at the units' own words. In 0x400100 only the bits for a refused method, a refused class, FECS and an exception end the step; others are told.
- **The two cores are judged by "halted" only.** While they work they need not say that they wait, so 0x60 is not demanded; another value is told. The plan had demanded it.
- **FECS's old answer is cleared and seen to be gone** before each method, or it would be taken for the new one. A method without an answer stays open, and no other follows it.
- **In the lists the PMU's program and the temperature get their look every 10 ms.** After each bundle the engine must have taken it. A hang is told with list and entry, never with address or value. What a list has left refused is found at its end.
- **What a setting reads back ends nothing.** Eight settings of the engine and FECS's current context are read again after the write, and another value is a note: nobody has shown on our board that these bits stick, and NVIDIA's driver does not look. A refused write still ends the step by its error flag, and a wrong state by the waits, FECS's marks and the channel's.
- **The GPCs get the debug pages of step 3,** as step 3 wrote them, and never what the hub's registers read by then: they are addresses in memory that no page table guards. If the hub answers with another value, the step ends before its first write. If it does not answer, that is told. The count of cache slices is the hub's, or that of step 3 without an answer.
- **Graphics engine 0, and only that one.** The device table of our board has two devices of type 0. Number 0 has reset 12 and runlist 0xc00000. Number 1 has reset 1 and runlist 0xc00c00, and is in reset. Step 7 takes the device of type 0 with number 0. There must be exactly one, the first on its runlist, with reset number 12 and a runlist that we have registers for. Others of type 0 are printed in step 6 and not used. One that shared the runlist or the reset of number 0 ends the step before its first write, and in step 6 a copy engine with the reset number of any other engine does. The window permits only the runlist that was taken.
- **All engines on the graphics runlist must be out of reset** before the first write, by the device table: on our board copy engines 0 and 1 beside graphics engine 0. One in reset would stop the PBDMA before the first command.
- **Two words count only with a reason.** FECS's error word is told, and shown with an event or a refusal; NVIDIA's driver reads it only then. Of FECS's events those that the driver enables are errors, without the one for a corrected memory error. And whether the engine is busy after mark C2 is told: the mark came because it was idle, and by a comment of NVIDIA's the bit can say "busy" without a context.
- **One bit of an instance block is the chip's:** bit 3 of word 132 says how the engine's state was saved. Once FECS has a block it may be set, which is told. All other bits stay judged.
- **A flag has one owner.** A PMU that does not answer leaves the same bus flag as a refused write. So in step 7 it is cleared right after the look at the PMU, and in the lists the flags are looked at right before.
- **Mark C1 is the host's alone.** It says that the channel runs. Only mark C2 says that the compute class was selected.
- **After a failure the graphics engine stays out of reset.** The channel gets one try to leave, and the board goes off.

**The first run on the board,** 2026-12-29, image `28f155f9…` with step limit 7, from a cold start: steps 1 to 6 passed. Step 7 ended while it only looked, with `the device table: it does not have one graphics engine`. Nothing was changed in this step, no error flag was left, the guard bands were unchanged, and the board switched itself off as intended. The cause was a mistake of ours: the step demanded exactly one device of type 0, and the board has two. Step 3 had always looked for number 0. The logs of step 6 had shown both engines, but the simulator and the stand-in in QEMU had an invented table with one, so no test could fail.

What follows from it: both now have the board's own table, all 20 rows, with its copy engine 2, and what the runlists, PBDMAs and the memory unit read on the board. They panic at any access to the runlist of graphics engine 1 and at any write that would take it out of reset. All values that the look had read up to there passed. The checks behind it have not run on the board: by the values that the probe read they pass. One is not known from any log, what 0x001714 reads after a channel has used BAR2; the step now prints it before it judges it.

**The second run passed,** 2026-12-30, image `526c5a4a…`, commit 11f3ca2, step limit 7, from a cold start. 0x001714 read 0xb027bf5f, as written. FECS bound the first context after 102 us and saved it after 202 us. Lists 5, 4, 28, 34 and 7 took 408, 11173, 15761, 786 and 1849 us, and the longest wait for the engine was 2 us. No write was refused, and every setting read back as written. Submit 2 us, mark C1 103 us, mark C2 406 us, channel off after 220 us. FECS's current context was 0 after C1 and the channel's after C2, so the context is loaded only for the first command that needs the engine. 177 words of the channel's own image changed. All eight error words answered, none had a new bit. 120 s of watch were quiet, 36.9 °C at most.

One finding: all five of FECS's marks were in the image after "bind" already, with 13 words of its head changed. They therefore prove that FECS had the image, not that it saved the state. That the state is good is shown by mark C2, and by the kernels of step 8.

**The stack.** UEFI's is all there is, and its specification asks for no more than 128 KiB. The first boot in QEMU overflowed it: each step handed its state to the next by value, and steps 5 and 6 alone had come to about 100 KiB. Now the large parts are on the heap and each step has a frame of its own: 47 KiB for all of steps 1 to 8, and as much for steps 1 to 7. (Until the review of step 9 this said 40, by a way of measuring that missed frames: decision 24.) `test-orin-gpu.sh` measures it in each boot and fails above 56 KiB.

*Alternative:* let FECS save into the channel's own image. Fewer pages, but a failed save would leave a half-made image where the channel uses it.

### 23. Step 8 runs two kernels on the channel of step 7

**As built,** on the PC and in QEMU; not on a board yet. `vector.rs` has the memory and the numbers, `vector_run.rs` the launches.

- **One channel in a boot,** so step 8 cannot make its own. With a limit of 8 step 7 does not take its channel off. It prints that it is done, step 8 gets a limit of its own, 30 s, and the stop and the last look at all memory come once, after the kernels. With a limit of 7 nothing is different from before.
- **Without our kernels the limit falls to 7.** Image and manifest are read from `\gpu` while UEFI runs: at most 1 MiB and 4 KiB, checksum compared, read in full by the parser of decision 13. Both kernels must be in it with the parameters that we know, and without shared memory or barriers. Anything else is told, and step 7 is the last one.
- **All memory of the launches is in the channel's tables from the start,** checked with the rest before the submit. Code, constants and inputs are read-only for the GPU. It may write to descriptors, marks and results.
- **A result cannot be an old one by chance.** Each launch of `vector_add` begins one number later in its first input. The result goes to the next of eight places, and before that the place gets the complement of what must come. The inputs use all bits of their fractions, so most sums are rounded, and none is below the smallest normal number.
- **`write_last` asks whether "finished" is true.** It counts for a while and writes at its end. The first launch does 1000 rounds. Each one after it does as many as take 20 ms at the fastest pace so far. A measured time always has some of our own in it, up to 100 µs between two looks or 27 ms for a line, so the first long ones are too short, about the fourth is right, and none is longer than wanted. The results are compared at once after the finish sequence and once more 5 ms later. If they are wrong at first, they are looked at for up to 250 ms, because the kernel may still run. Right by then is a failure with its own text: the report came before the kernel's end.
- **Only a long kernel shows that.** A kernel that ends before the first look at its results hides a report that came too early. Our first version made all 99 launches from the time of the first, which is almost only our own 100 µs. By the wait counts in our real code, 8 rounds in 22 cycles, they would have run 1 to 2 ms instead of 20. That is calculated, not measured. If the long launches take less than 5 ms longer than `vector_add`, that is told, and it is no failure.
- **Compared is everything,** all 1024 numbers of each launch, bit by bit, and the pages before and behind. After each of the three parts, and at the end: code, constant banks, descriptors, inputs, the last result at each place, and the memory between them.
- **A used descriptor may change,** and that is only told: how many, which words, and for each word the first launch with the old and the new value. The hardware may keep its state there, and by NVIDIA's class header some of these fields share a word with bits that we set, such as the dependence counter in word 4 and the queue's size in word 5. Nobody has said whether this chip writes them. No descriptor is used twice, and each was read back in full before its doorbell, so a change says nothing about results. The plan had judged the words that we set; that could have failed a good run. Descriptors not yet used and the bands beside them must not change.
- **Error words of the SMs count when they are new.** They are read before the first launch and after each part. In an SM's warp error the low half counts, and in its global error the bits that the SM is told to report (0x1174). If none of these was set before and one is later, the step ends. Other bits are only told: no header names them. One that does not answer is left out and counted in the last line. No pass needs any of them, nor the time in a report, nor the channel's own count of entries.
- **Whether the engine is idle after a part is only told,** as after mark C2: each mark comes because it was idle, and all results were compared by then.
- **The report says whether the last launch had its time.** One whose doorbell was not rung, or that still ran when the step ended for another reason, has no mark, and that says nothing about it.
- **One error answer of an error flag ends nothing** (0x120058, 0x12005c, 0x1100). Step 8 reads each more than 3000 times. The register is asked again for up to 1 ms, then all three once more behind the fences. The bus flag that such an answer leaves is cleared and told with the register's name. This holds in steps 5 to 8, wherever the PMU is looked after, and not for the look that follows an error answer of another register. Step 3 is as it was. One thing is given up for it: a refused write of ours that leaves only that flag, in the same moment, is told but does not end the step. The two fences stay as they were: nobody says what they read, so an error answer cannot be told from their value, and the flag that it leaves ends the step.
- **The work gate is asked before each doorbell.** If it is closed, the step ends as failed, and the board goes off: a pass with fewer launches would say less than its text.
- **A line for every 25 launches** and none in between. A line takes 27 ms, and 201 of them would take most of the time.

*Alternative:* one launch, and the others in another boot. Each boot costs a visit and the same risk up to step 7.

**On the board,** 2026-12-30, the same image with step limit 8, from a cold start, passed at the first try: 201 of 201 launches right, all results compared.

| Launches | From doorbell to mark, least / mean / most |
|---|---|
| `vector_add`, the first | 111 us |
| `vector_add`, 100 | 103 / 103 / 106 us, which is one look of the CPU |
| `write_last`, 99 long ones | 2176 / 19886 / 20097 us |

The last `write_last` did 1810590 rounds in about 20 ms at 306 MHz, about 3.4 clocks for each. No descriptor was changed by the chip, no SM word had a bit, and no error answer came. The channel was off after 218 us, and 883 words of its image had changed. 0x4041b0 read 0x00200000 after C2 and 0 in the boot before, without any error. 120 s of watch were quiet, 37.5 °C at most.

### 24. Step 9 judges a matrix product by a proven bound

**As built,** on the PC and in QEMU; not on a board yet. `matrix.rs` has the memory and the numbers, `matrix_run.rs` the launches.

- **What is new on the board is the kernel, and nothing else.** `mv_panel` multiplies a BF16 matrix with one vector, in blocks of 128 threads, a row for each. It uses neither shared memory nor a barrier, so it launches with the descriptor of step 8 and other values in it. The refusal of shared memory stays. The weights lie in panels of 32 rows, four columns at a time, so that threads of one instruction read neighbours.
- **41 launches,** all after the 201 of step 8, one at a time, each with a descriptor, constants and commands of its own; the results go to two places in turn: 256x1024 once, each shape once, each shape five times with the vectors in turn, 6272x1024 ten times. The shapes are Granite's, the last one a sixteenth of the head. With a limit of 8 every event is as before; a test compares them.
- **The weights and vectors are made up,** by a formula with another seed in each boot. Weights have exponents 118 to 125, inputs 126 and 127. So each product is a multiple of 2^-40 below 1, a sum of 2048 needs 51 bits, and the CPU's `f64` holds it without an error. Real weights come in step 10; this argument does not hold for them.
- **What decides is |y - r| <= g S,** with r the exact sum, S the sum of the absolute products, g = k u / (1 - k u), u = 2^-24, k = columns / 4 + 2: 1.54e-5 for 1024 columns. A product passes at most columns / 4 fused steps and two additions, each rounded once. This is arithmetic and no guess about the chip, so no logged value is needed for it. On the PC's GPU the largest error was 1.1e-7 S.
- **Whether every bit is the CPU's is always looked at and only told.** The bound sees only a small part of errors in the lowest bit of a weight, 8 % on the PC. A log with less than `bits equal in 41 of 41` is a pass that somebody has to explain before the next boot.
- **The layout is stated twice.** Memory is filled word by word, by a formula that knows no rows. The CPU's answer finds a weight by row and column in a way of its own.
- **The CPU's answers are ready before the first launch,** so it never competes with the GPU for memory while a time is taken. It works in pieces of 32 rows, with a look after the PMU between, which has to come every 100 ms. In QEMU the longest time without one is about 12 ms; the board tells its own.
- **The second reader compares numbers with sizes.** For this kernel it states in decimal: weights rows x columns x 2 bytes at a multiple of 256, vector columns x 4 at a multiple of 16, result rows x 4, rows a multiple of 128 and equal to the threads. Until now nobody compared an argument that is a number with the memory beside it.
- **The page tables are read in full once,** when the memory of launches is first checked, and compared again after each part. Before, they were read before each launch.
- **Looks for the mark come every 20 us** instead of 100, as the time shall say how fast the memory is. That holds for these launches only.
- **After wrong results** the report says how many rows, in how many blocks, the first one with its bound, and which other vector they would fit. Then it looks up to 50 times, 5 ms and three flushes apart, whether the right ones still come, as in step 8, and says how long that took. The step fails either way, but a late result is reported as `the kernel ended after its report` and not as a wrong number, since a failed run is not repeated. `write_last` has shown on the board that the mark comes at the kernel's end, but only for 4 KiB of results; the largest product writes 24.5 KiB.
- **Without the kernel, or if `\gpu\matrix.txt` says anything but 1, 2 or 3, the limit falls to 8.** No file means case 1. Cases 2 and 3 are decision 25.
- **Told and never judged:** GB/s, times, bits, and the memory's rate, which the power controller may raise by itself.

**Narrowed, openly.** Tasks 8.2 and 8.3 of the first plan asked for block sizes 1, 64 and 256, and for 60 seconds at 306, then 408 MHz.

| Was planned | Now | Why |
|---|---|---|
| Shared memory in the kernel, its sizes in the descriptor before step 9 | Not used. Still refused | Nothing we may use has a source for those fields, and the product does without |
| 408 MHz in step 9 | Moved to step 12, speed | At 204 MHz the memory gives 6.5 GB/s at most, by calculation. A faster GPU would show nothing |
| 60 seconds of launches | Case 2, a boot of its own | It needs places of launches used again and a ring that wraps. Both are changes in the code that decides where the GPU writes, so case 1 runs first |
| Weights where Granite's will be | Case 3, a boot of its own | It needs a second range in the second reader and 340 pages of tables |

**Full sizes.** QEMU takes at most 512 rows, as it is too slow for more within the step's 20 seconds. 6272 rows in 49 blocks have run in the simulator of the tests, there also with the real image, and on the PC's sm_86. On sm_87 the board is the first.

**Stack.** The steps run on UEFI's 128 KiB. The vectors, 32 KiB, were first made as an array, which the compiler built on the stack: 74 KiB in all, and the check in QEMU still said 40, because it looked only where registers were read or memory was cleaned. Now they are made on the heap, and the test build fills the free stack with a pattern and tells the deepest change, interrupts included: 47 KiB with a limit of 8 or 9, against a limit of 56.

**Power, by calculation from another board's figures, and not measured on ours.** At the supply: 24 W for step 9 and for Granite at 306 and 204 MHz; 33 W if the power controller raises the memory's rate to 3199 MHz; 33 to 38 W with the GPU at up to 918 MHz as well. The limit stays 35 W. Before the memory's or the GPU's rate is raised, a wattmeter is needed; above 32 W measured, no further stage. If the board goes dark, take the supply as the first suspect and do not repeat the stage.

*Alternative:* real weights at once. 705 MB must then be read, checked and rearranged in the same image, and a failure has more possible causes.

**On the board, case 1,** 2026-12-30, image `3522ca01…`, commit d081618, from a cold start, passed at the first try: 41 of 41 products right, and every bit the CPU's in all 41.

| Shape | Mean time | GB/s of weights in the mean |
|---|---|---|
| 256x1024 | 270 to 275 us | 1.9 |
| 1024x1024 | 451 us | 4.65 |
| 1024x2048 | 843 us | 4.97 |
| 4096x1024 | 1583 us | 5.29 |
| 6272x1024 | 2392 to 2397 us, 2408 us at most | 5.35 to 5.37 |

So uncached 4 KiB pages give four fifths of what the memory can deliver at 204 MHz, and that rate did not move under this load. Each launch took 359 to 530 us beside the kernel's time. The CPU's answers took 347 ms, with at most 1.6 ms between two looks after the PMU. The channel was off after 220 us. 120 s of watch were quiet, 37.5 °C at most.

### 25. Launches use memory again, and weights get a window of their own

**As built,** on the PC and in QEMU; not on a board yet. Step 10 is to use both as they are. Both are chosen by `\gpu\matrix.txt`. Without it case 1 of step 9 does the same as before they were built: all events of a run in the full sizes, addresses and lines included, were compared once with those of the commit before.

**Case 2, launches without end.** After case 1 come, for 60 s, the 184 matrix products of one Granite token, over and over: 28 times queries, keys, values, the way out of the attention, into and out of the MLP, then the head in 16 parts. They read 704,643,072 bytes, as Granite does, so the time of a round is what the matrix products of a token take.

- **248 places, 512 entries.** Launch n has descriptor, constants, commands and mark at place n mod 248, and entry (n + 2) mod 512 of the ring, whose first two were those of step 7. NVIDIA's driver wraps its ring the same way. Marks count on, so an old one is never taken for a new one.
- **The type permits it, not a rule.** Only `Idle` writes the memory of launches. It exists only while no launch runs, and preparing the next one consumes it.
- **The CPU clears the old mark, writes the place in full and cleans it.** A used place is first compared with what its last launch had. Only then it is written over.
- **The second reader** has both formulas in decimal. For a place that is used again it reads this place and the whole ring: each entry must be 0 or that of the last launch it had, and between the old and the new put pointer there is one entry, ours. Everything else is read after each part, and in the minute every 5 s.
- **Vectors move, too.** Before each launch the CPU writes a vector to one of four places, always another one than was there. A GPU that sees old memory gives the results of another vector, and the report names it. An old bank or descriptor gives another shape's results, and an old list of commands an old mark. The model of the GPU does each of the four, and each ends the step.
- **The minute ends** at the end of a launch after 60 s, or after 120,000 launches, which is only told (240,000 since 2027-01-01, see `orin-llm-speed-v1`, design decision 15). The gate is asked before each doorbell.
- **Told:** the time of a round for the kernels alone and with everything between them, what a launch takes beside its kernel, GB/s, bits, the memory's rate every 5 s.

**Case 3, the window.** 45 matrices of 7680 x 1024 fill 707,788,800 bytes. One product comes from the region as in case 1, then each of the 45 once.

- **Where.** UEFI gives the memory; it must lie at or above 0x280000000 and below 2^37, with 64 KiB of guards on each side. The GPU sees it from 0x40000000 to 0x6a300000, a second range that the second reader permits, below the 4 GiB that we have used so far.
- **Read-only by its type.** `region::Window` hands its memory out once, as a piece that no table can show writable. The second reader looks at the right again, for each of the 172,800 pages.
- **Filled before step 1,** when the GPU has no power, in parts of 1 MiB with a look at the temperature between. Each part is cleaned and read back, and its checksum kept. If that fails, no GPU step is done and the board runs on.
- **Looked at again at the end,** after a pass and after a failure. A difference names its MiB.
- **`weights.rs` knows no content.** It takes the weights word by word. Step 10 gives it other words.
- **The CPU works out one vector for each matrix right before its launch.** It never works while the GPU does, as both share one memory.
- **The PMU waits while the tables are made and checked.** On the PC, without optimization, checking them takes 15 ms; in QEMU all of it takes 58 ms with the full size. It has to be looked after every 100 ms, so only the temperature is looked at meanwhile, and the board prints the longest time.
- **Without the memory,** or if too little is left for the heap, the limit falls to 8 with a line.

**What is judged, and with which logged value it passes.** Nothing new of the chip is judged. Marks, results, bands, guards, error words and the state of the PMU, FECS and GPCCS are judged as in decision 24. The entry of the ring must be the one we wrote, as it was after both marks of step 7 on the board. That the channel has read as many entries as doorbells were rung (203 in the log, now modulo 512) is only told, and so are changed descriptors (none in the log).

**In QEMU** the minute has 12 s and 128 rows at most, which is enough for the ring to go round, and the window 45 MiB with 512 rows for each matrix. The full window was filled, mapped and checked there once, by hand. All 45 products in their full size have run in the simulator of the tests, by hand as well, since they need 700 MB.

*Alternative for the ring:* a new channel after 510 launches. It would need FECS again and a second image of the context, both of which happen once in a boot by design.

**On the board, case 2,** 2026-12-30, image `73d07b53…`, commit 3482a32, from a cold start, passed at the first try: 120041 of 120041 products right, every bit the CPU's in all of them. The 120000 launches that are enough were done after 48015 ms, so the minute was not used up.

- **The memory's rate rose by itself.** It was 204 MHz up to the first launches of the minute and 2133 MHz at the first look 5 s later, stayed so until the channel was off, and was 204 MHz again in the watch. We asked for nothing. The power controller did it, and only for a lasting load: neither step 8 nor case 1 was long enough.
- **Speed at 2133 MHz:** 24.83 GB/s of weights over the whole minute. The 184 launches of a token took 28370 us in the kernels in the mean, 73122 us with everything between them. Each launch took 243 us beside its kernel in the mean, 5369 us at most. So our own work between two launches is now the larger part.
- **Heat:** 38.5 °C at most, fan about 6200 rpm. The supply held. The power was not measured.
- The ring wrapped more than 230 times. The channel's page said 436 entries at the end, which is (2 + 201 + 120041) modulo 512.

**On the board, case 3, first run,** the same day and image: failed in step 7 with `a window that is not a whole number of tiles`. 675 MiB lay at 0x433c56000 and were written and read again in 1879 ms, as they should be. But a real board allowed at most 6272 rows, which cut the tiles of 7680 rows down to 6272. The channel's tables were not made, so the GPU had no address of the window. The board switched itself off. The only test of the full size had set 7680 rows by itself, and so tested a board that does not exist. Now the limit is the tile's own number, the build fails if the window is no whole number of tiles, and the tests of the full sizes take the real board's number.

**On the board, case 3, second run,** the same day, image `e937d738…`, commit 979d1a0, from a cold start, passed: 46 of 46 products right, every bit the CPU's in all of them. So the graphics engine, too, reads addresses above 0x400000000, through 4 KiB pages.

- The 675 MiB lay at 0x433c56000, were written and read again in 1888 ms before step 1, and compared again in 312 ms at the end: unchanged.
- Making and checking the tables with the window took 10752 us without a look after the PMU.
- 7680x1024 took 2933 us in the mean, 2963 us at most: 5.36 GB/s at 204 MHz, the same as from the region. All 45, with the CPU's answers between them, took 5192 ms.
- The memory's rate was 204 MHz during the launches and 665.6 MHz at a look after the last checks, again without a request of ours. So it has at least three values.
- 249 entries of the ring read, 38.0 °C at most in 120 s of quiet watch.

### 26. Step 10 gives the GPU all products with weights, and nothing else

**What exists:** the boundary in the runtime, the weights in panels with their check, the kernel's stand-in on the CPU, the comparison, and the step for the board (2026-12-30). It has run in the simulator and in QEMU, and once on the board, where the second pass ended early by a mistake of ours: "The first run on the board" below. **Step 10 has not passed yet.** It uses what cases 2 and 3 of step 9 have shown there the same day: memory of launches used again, and the window for the weights.

**Who knows what.** The steps in `arch/nvidia` know no model, and `onnx-rt` knows no GPU. `answer.rs` has the two traits between them: `Model` fills and checks the copy and answers, `Gpu` multiplies and gives the PMU its turn. `arch/aarch64/src/gpu_answer.rs` joins them. The step, `answer_run.rs`, keeps the first failure, rings no doorbell after it, and does not believe a model that says all went well.

**A hybrid.** The GPU does the 169 products of a token with weight matrices, 352 million multiplications. Embedding, norms, rotary, attention, activation, cache and the choice of the token stay on the CPU, in the code that has given the reference answer on this board. Serial says so beside the answer. Call it "Granite with all its matrix products on the GPU", never "Granite on the GPU" alone.

**How it is put together**

- **One boundary,** `MatrixProduct` in `onnx-rt`. The session hands it every product with a weight matrix. The session's own code is the default; `through()` lends the same session, with the same sequence, to another one. So one loaded model gives the CPU's answer and then the GPU's.
- **An error ends the answer.** The CPU never does a product that the GPU failed at: the answer would not be the GPU's. An error from the work gate keeps its reason.
- **One copy of the weights in panels,** `PanelLayout`: each matrix at the next free place, 704,643,072 bytes for Granite 350M, 172,032 pages without a rest. The file stays where it is, for the embedding and for comparing. A matrix whose rows are no multiple of 128 is filled up with rows of zeros. Granite 350M needs none; the tiny model for QEMU does, and so the rules for launches hold for it unchanged.
- **The check is a second statement of the layout.** It goes through the model by row and column and computes in decimal where the kernel will look. It runs after the whole copy is written, so matrices over each other show, too. A test changes each byte of a small copy in turn and gets its row and column.
- **Launches of at most 6272 rows,** the largest of step 9. So the head is 16 launches, everything else one each.
- **All of it can be interrupted.** Filling, checking and comparing call their caller every 32 rows, that is every 64 or 128 KiB. The PMU has to be looked after every 100 ms. While the CPU works between two products the session calls `between()` before each of its operators.
- **The model is never freed.** The steps borrow it for ever (`&'static mut`). Its tokenizer has a hundred thousand words, each a piece of memory of its own. The first version freed them at the end of the answer, with the channel still on and nobody looking after the PMU, and after a failure before the channel was stopped. No log would have shown it. The board ends in a power cut anyway.
- **Each kind of failure has a reason of its own:** a product outside its bound, another answer than the CPU's, counts that do not add up, or something that failed on the CPU. The first version called all of them "outside its bound, or the answer is not right".
- **A result that nobody wrote must not pass for one.** Nobody compares the products of the timed answer. So before each launch every row holds a signalling NaN with 21 bits of its own place, 0x7fa00000 and more, which no sum can give. A row that still has it was not written. A result that is infinite or no number is a failure, too.
- **Without a model that has given the recorded answer on the CPU there is no step 10,** and step 9 is the last one: another prompt, no model, no window, or a `matrix.txt` that does not say 1.

**Numbers for Granite 350M**

| Product | Rows x columns | Each token | Launches | Bytes for each |
|---|---|---|---|---|
| k, v | 256 x 1024 | 56 | 56 | 524,288 |
| q, o | 1024 x 1024 | 56 | 56 | 2,097,152 |
| into the MLP | 4096 x 1024 | 28 | 28 | 8,388,608 |
| out of the MLP | 1024 x 2048 | 28 | 28 | 4,194,304 |
| head | 100352 x 1024 | 1 | 16 of 6272 rows | 205,520,896 |
| **in all** | | **169** | **184** | **704,643,072** |

A token of the prompt other than the last needs no head: 168 launches. The reference prompt of 37 tokens takes 6,232, the 7 steps after it 1,288, the comparison before it 184, and the second pass 7,520 again: **15,224 launches and 47.9 GB read,** half of them for the second pass. Memory for 248 launches therefore has to be used again about 61 times.

**On the PC** (2026-12-30, `granite_checkpoint.rs`, ignored by default): with the stand-in and with `mv_panel` on the RTX A2000, on the real weights, the 8 tokens are the reference's. All 169 products of the first token have the CPU's bits in the kernel's order. The strongest logits after the prompt are within 0.00022 of the reference and all logits within 0.00007 of the session's own.

**In QEMU, the real model, before there was a second pass** (2026-12-30, by hand, twice: before and after the reviews, with two numbers changed: the window in its full size, and hours instead of 60 s). The kernel read the 705 MB file, answered on the CPU, filled and checked 704,643,072 bytes, went through steps 1 to 9 and answered again with the stand-in for the GPU: 169 of 169 products with equal bits, the largest error 0.083 of the bound, 7,400 products in 7,520 launches, the reference's words, no logit further than 0.000082 from the CPU's in any of the 8 positions. So size and place of file, window, heap and stacks go together. **It says nothing about the GPU:** the stand-in computes on the CPU, slowly, and QEMU has no caches. The tests in CI take the tiny model.

**What is judged, and the value it passes with**

| Condition | Limit | Known value |
|---|---|---|
| The CPU's answer, before the GPU is touched | the 8 reference tokens, else the limit falls to 9 | the board's first answer, 2026-12-28: `791, 6864, 315, 9822, 374, 12366, 13`, then `the model ended it` |
| The copy, before GPU step 1 | every weight at its place, and zeros behind them. Else no GPU step is done | Our own memory. On the PC and in QEMU, with this model |
| The whole window, after the last launch | a checksum for each MiB, and both guards | Our own memory, read-only for the GPU. In step 9 weights and guards were as they must be |
| Each result of the 169 products of the first token, and of the 7,400 of the second pass | the bound below | Arithmetic. Step 9 on the board: 41 of 41. On the PC at most 0.083 of the bound with these weights |
| Each mark | 1000 ms | step 9: 2417 us at most, in 120,082 launches of two boots |
| Each row of each launch | written, and a finite number | step 9: all rows of all these launches had the CPU's bits, which are finite. On the PC all 7,704 launches of Granite |
| The memory beside each result | as before the launch | the same launches of step 9 |
| The model's count of products and launches | 169 and 184, then twice 7,400 and 7,520; and the launches are the doorbells whose launch ended well | the same count on the PC with the real model |
| The GPU's answer | the 8 reference tokens | the CPU's on the board, and the GPU's on the PC. The best token leads by 6.98 at least, and the two back ends differ by 0.00007 |
| Guard bands, error words, engine, temperature, PMU | as in step 9 | step 9 passed with them |
| The logits of the second pass, at all 8 positions | every bit as in the timed answer | the same computation a second time, see below. In step 9 on the board all 120,128 products had the CPU's bits, thousands of them for the same numbers |
| Time for the second pass | 240 s | 16 to 19 s expected by the pace of the first run on the board, 173 s if the CPU were as slow as in case 3 on the board, see below |
| Time for the compared token and the answer | 60 s | from the times of step 9: 6 s in kernels at 204 MHz, 2 to 4 beside them, about 1 for the CPU's operators, and the comparison of one token on the CPU. In case 3 the CPU's own answers for as many weights took 5 s; this comparison was expected to take 5 to 12 s, and about 1 s since it uses NEON. In all 10 to 25 s |

**The bound** is that of decision 24 with two additions for real numbers: g S + 2^-53 n S + k 2^-149, with n columns and k = n / 4 + 2. The exact sum no longer fits an `f64`, whose own roundings are the second part. The third is for results too small to be normal. **It must not be made tighter by what was measured.** Made-up numbers came to 1.1e-7 S; Granite's own reach 0.083 of the bound, about 1.3e-6 S, in the products into the MLP, where one input is thousands of times the median and stays in the sum while hundreds of small ones are rounded onto it. A limit guessed from step 9 would have failed a right product.

**The bound is weak, and the bits are the sharp sign.** With Granite's activations S is mostly the work of a few large inputs, and small terms are lost in the room it gives. We took the first token's 169 products and asked for each single weight, in up to 4,096 rows of a matrix, whether the bound would notice that its term is missing:

| Matrices | Noticed, on average | In the worst matrix |
|---|---|---|
| all 169 | 88 % | 21 % |
| k, q, o, v | 89 to 94 % | 85 % |
| into the MLP | 84 % | 69 % |
| out of the MLP | 78 % | 21 %, `model.layers.27.shared_mlp.output_linear.weight` |
| head | 96 % | |

In that worst matrix any one of 61 % of the columns could be missing without a single row leaving its bound. The answer would hardly show it either, as the best token leads by 6.98. So **a log with fewer than 169 of 169 products with equal bits is a pass that somebody has to explain before the next boot,** as in decision 24. For that, `Checked` keeps the number of results with other bits and the first of them, and serial shows both: the matrix, the row, the bits of the GPU and of the CPU, and the part of the bound. It is not judged: step 9 had 41 of 41 on the board, but for made-up numbers.

**Told and not judged,** as no log of the board has a value: the distance of the logits from the CPU's in the same boot, after the prompt and after each step (see below); in how many products of the first token every bit is the CPU's, how many results differ and the first of them (see above); all times and rates; the memory's rate; the longest time between two looks after the PMU, and the longest one outside of a launch, with the launch before it.

**A wrong product in the timed answer shows in its logits,** and hardly ever in its words. The kernel keeps the CPU's logits of all 8 positions, 3.2 MB, and tells the largest distance for each. Since the second pass exists, the logits must also have its bits, which is far sharper. On the PC, with the real model and one wrong launch in each of 36 runs (2026-12-30, `one_wrong_product_of_the_answer_shows_in_the_logits`): a result of zeros, a quarter of the columns missing, or an old vector.

| | Words the same | Largest distance of a logit |
|---|---|---|
| No fault, all 8 positions | yes | 0.000048 to 0.000071 |
| Fault in the prompt, 18 runs | 18 | 0.020 at least, and seen in all positions |
| Fault in a step, 18 runs | 16 | 0.80 at least, **and nothing before that step** |

With the runtime as built for the board, in QEMU, the 8 positions gave 0.000037 to 0.000082 without a fault. A review found 0.0028 for one of its faults in the prompt. From 0.001 on serial has a NOTE behind the line of success. The distance fails nothing: no board has given a value yet. **A NOTE there is a pass that somebody has to explain before the next boot,** as with other bits. The first version looked only after the prompt, and would have shown a perfect distance beside a wrong product in a step.

**The longest time without a look after the PMU** that is known from the board for the CPU's operators is 87 ms, in the answer of 2026-12-28 with this runtime (`2026-12-28-hello-world.log`; its first image, without speed as the goal, had 162). That includes the CPU's matrix products, which step 10 leaves to the GPU, so less is to be expected. Which operator took how long is not known. Without the launches the longest time was 47436 us in QEMU with the real model, where the CPU's own answer is 15 times slower than on the board. For the tables with the window the board needed 10752 us (case 3). QEMU's longest time of all, 925883 and 1573524 us in two runs with the real model, proves nothing: that is one launch, which the stand-in computes inside the doorbell.

**Bits without a library.** The CPU needs the kernel's fused operation for real numbers. A BF16 times an `f32` is exact in `f64`. If the sum there is not, its last bit is made odd, and then rounding to `f32` gives what one rounding would. No NEON and no `unsafe`; 4 million random triples, 6,000 near halfway and all special values equal the C library's.

**Speed: perhaps slower than the CPU, and that is no failure.** With the times of step 9 the products of a token take 147 ms, 109 without the head. Beside each kernel step 9 needed 365 to 530 us, mostly for comparing, which the answer does not do; the goal is 100.

| | CPU, measured | Hybrid at 204 MHz, calculated |
|---|---|---|
| A step | 167 ms, 5.99 tokens/s | 147 ms in kernels, about 20 on the CPU, 18 to 98 beside the kernels: 3.8 to 5.4 tokens/s |
| Prompt, 37 tokens | about 3.2 s | 4.1 s in kernels, about 0.4 on the CPU, 0.6 to 3.3 beside them: 5 to 8 s |

**The memory's rate decides, and it is not ours.** In case 2 of step 9 (2026-12-30) the power controller raised it by itself from 204 to 2133 MHz within the first 5 seconds of steady launches, and a token's 184 products then took 28 ms in kernels instead of 147. Here the CPU works between the launches, so nobody knows whether it does so again. If it does, a step takes about 28 ms in kernels and 65 to 120 in all: 8 to 15 tokens/s, faster than the CPU alone. Serial shows the rate after each part. **On the board** it was 665.6 MHz after the first token and after the answer, a rate that we had not seen before. A step took 122 ms.

`mv_panel` takes one vector and reads the weights again for each token of a prompt; the CPU reads them once for 16. A kernel for several vectors is what makes the prompt faster, and the memory's rate what makes the steps faster. Both belong to step 12.

**The second pass: every product is compared** (2026-12-30, the owner's decision: the GPU is to be tested in full, not trusted). After the timed answer the same prompt and the same tokens go through the model once more. This time the CPU works out every product, too, with the back end that compares the first token.

- **The time is taken of the first pass only.** Its words, speed, distances and launch times are on serial before the second pass begins, so that a failure there hides none of them. The failure ends the boot as always.
- **What it proves.** For the second pass everything: 7,400 products, each row against its bound, and how many products have the CPU's bits. For the timed answer less, and serial says so: its own products were not compared. Its logits must have the same bits as those of the second pass, at all 8 positions. That speaks against any fault that changes a logit.
- **A very small fault can be rounded away before it reaches a logit.** The way out of attention and of the MLP is scaled by about a quarter and added to larger numbers, so a wrong lowest bit there may be lost in the `f32` sum. Then all logits are equal, and nobody sees it in the timed answer. The 36 faults that we tried with the real model were gross ones. A checksum of each product's bits in both passes would close this; it is not built.
- **171 of the 7,400 products reach no logit,** so for them equal logits say nothing about the timed answer, however wrong they are. In the last layer later tokens see only keys and values of the earlier ones: four products for each of 36 tokens of the prompt. And the first token attends to itself alone, whatever its query is: one in each of the 27 other layers. A test changes each product of a short prompt and finds exactly these. They cannot change the answer either. In the second pass they are compared like all others.
- **Other bits in a logit are judged, not told.** It is the same computation with the same numbers. The kernel has no choice of order: a row's sums belong to one thread. In step 9 on the board all 120,128 products had the CPU's bits, thousands of them for the same matrix and vector and at two rates of the memory. The CPU's part is one core that does the same operations in the same order. On the PC the logits of both passes are equal, with the stand-in and with `mv_panel` on the RTX A2000. So another bit is a fault, and nobody could say in which pass. In QEMU the lowest bit of one result in the prompt changed 56 of the tiny model's 64 logits.
- **Other bits than the CPU's in a product stay told,** as for the first token. A kernel that rounded in another way would do so in both passes, with equal logits.
- **One wrong product in the second pass alone** fails the step if it is outside its bound, or if it changes a logit. An error within the bound that changes none is told and does not fail: fewer products with the CPU's bits, the first place, and a NOTE.
- **Every position must be there.** If the logits of the timed answer were not kept at one of them, the second pass fails before its first launch.
- **The first difference ends the pass,** as every failure does. After other logits at an early position the remaining products are not compared, and serial says how many were.

**The comparison had to become faster.** As it was, it took 5 ns for each multiplication on the PC, 65 s for the 11.8 thousand million of a pass, and would have taken the board minutes, not the 6 s of the CPU's own answer: that one is a plain sum in NEON, and this is the kernel's order with single roundings and two exact sums in `f64` beside it. `exact.rs` does the same three sums with NEON. Both versions give the same bits, tested under `qemu-aarch64`, and in the boots the NEON one is compared with the stand-in, which is other code. The exact sum now runs in four parts, which makes its own error smaller; the bound is the same.

**How long it takes on the board, by calculation:** 5 s in kernels at 204 MHz and 1 to 4 beside them, as in the answer, and 10 to 30 s for the CPU: 2 to 4 cycles for a multiplication. All in all 20 to 45 s. The first run on the board points to 16 to 19 s: 1,312 products in 2824 ms, or 169 compared in 544 ms, and a second for the last looks.

**The real model with the second pass, in QEMU** (2026-12-30, by hand, with the window in its full size and hours for both limits): 7,400 of 7,400 products compared, every bit the CPU's in all of them, the largest error 0.0834 of the bound, all 8 positions with equal logits, the farthest logit 0.000082 from the CPU's. The pass took 1597 s there, of which 1290 were the stand-in's kernels and some 300 the CPU's comparison and operators. QEMU is 15 to 25 times slower than the board at the CPU's own answer, so this, too, points to 10 to 20 s for the CPU. Again after the reviews: the same counts, bits and distances, in 1838 s beside other work on the PC. And once more with the code after the first run on the board and the audits: the same again, in 1745 s. On the PC the same with `mv_panel` on the RTX A2000: 7,400 of 7,400 and equal logits.

**Its limit of 240 s has a logged value:** in case 3 of step 9 it took 5192 ms to work out 354 million multiplications for a comparison, without NEON and with 45 launches between them. At that pace a pass takes 173 s, and that would be a slow CPU and no fault of the GPU's. The tests run the simulator at that pace and with this limit.

**What else it touches**

- **The PMU, the temperature and the gate** have their turn after every 32 rows of a comparison and before every operator, but not again within a millisecond: 360,000 looks would have cost seconds. The PMU wants one every 100 ms.
- **Lines on serial take time as well,** 87 us for each character. Step 10 writes some of up to 20 ms, and a heartbeat of 14 ms may come between. So somebody looks after the PMU between any two of them, or serial would be the longest time without a look, 40 to 55 ms, and hide that of the operators. After a failure there are no such looks: the first one stays the reason.
- **The GPU waits longest** while the CPU compares the head, 103 million multiplications after its 16 launches, or the way into the MLP for 16 tokens, 67 million. That is 0.1 to 0.3 s, and 1.5 s at the pace of case 3. In step 9 the channel waited 0.57 s on the board. No limit of ours runs meanwhile but that of the pass: the one second for a mark begins with the doorbell. That a longer wait does the channel no harm is not shown.
- **The boot** gets longer by as much, about 3.5 minutes in all. No timer counts from the start: the monitor's limits begin with an alarm, and the watch of 120 s begins after the last step.

**Order on the board.** (1) CPU's answer. (2) Copy filled, checked, cleaned to memory, all before GPU step 1. (3) Steps 1 to 8, and case 1 of step 9. (4) The first token's products, compared. (5) The reference answer, not compared, word by word on serial, and its times. (6) The second pass over it, every product compared. (7) The channel off, then all memory, and the checksums of the whole window. (8) The watch. New on the board is that the GPU's results feed the next launch, the image with the model in it, and a channel that waits for the CPU for up to some seconds between launches, while the products are compared. In step 9 it waited 0.57 s; boots with case 2 and with case 3 had to pass before, and have: decision 25.

**Case 1 of step 9 stays in front,** though it was not planned: 41 launches and about 1.5 seconds. If something is wrong with this image or this boot, then it shows with made-up numbers in the region, where we know every value, and not first with a model in the window. 201 + 41 launches come before the model's, and 15,224 are its own.

**Memory on the board,** calculated from the logs of 2026-12-28 and of step 9:

| What | Where | Size |
|---|---|---|
| Kernel's heap | 0x100000000 or behind 0x280000000, the largest free piece | 1024 MiB, about 70 used |
| Region of the GPU | 0x27be00000, guards 0x27bc01000 to 0x280000000 | 64 MiB, 46.8 MiB of it free in step 9 |
| Window for the panels | directly below the model's file, about 0x4095c0000 to 0x4338e0000 | 675 MiB and 128 KiB, the model's part 672 MiB |
| The model's file | about 0x4338e7000 to 0x45d900000, as on 2026-12-28 | 672 MiB |
| Tokenizer, configuration, firmware, our kernels | above the file | 8 MiB |
| Stack of the GPU steps | UEFI's, 128 KiB | up to 50 KiB used in QEMU, and the test's limit is 56 |
| Stack of the model | in the heap | 1 MiB, 35 KiB used in QEMU with the real model |

UEFI gives the window the highest free place, so its address is a guess. In case 3, without a model, the window lay where the model's file will be, 0x433c46000 to 0x45df66000; the GPU has read all of that, and nothing below it yet. The kernel refuses a window below 0x280000000, and one that leaves the heap too little, and then step 9 is the last one.

**After a failure in the middle of a token** serial has the matrix at work, the launch, its shape, the place of its weights in the copy and of its vector, its first results, and then everything of step 9's report. The board goes off.

**The first run on the board,** 2026-12-30, commit c9d775a, from a cold start (`2026-12-30-gpu-step10-run1.log`). **Failed, in the second pass.** Steps 1 to 8 and case 1 of step 9 passed as before.

| Part | Seen |
|---|---|
| Copy of the weights | 704,643,072 bytes filled and checked in 1961 ms; the window from 0x4094d1000; 10718 us for the tables with it |
| The first token, compared | 169 of 169 within the bound, all bits equal, the largest error 0.0834 of the bound, 544 ms |
| The timed answer | "The capital of France is Paris.", the 7 reference tokens and then the end, 7,400 products in 7,520 launches, 4429 ms in all |
| Its speed | prompt 10.46 tokens/s, answer 8.22; the CPU alone, in the same boot, 12.39 and 6.12 |
| Its launches | 242 us each in the mean, 728 at most, 244 us beside each; 12.96 GB/s of weights |
| Its logits | at most 0.000082 from the CPU's, at all 8 positions |
| The second pass | 1,312 of 7,400 products compared in 2824 ms, all bits equal, then the failure at launch 9265 |
| Rates, temperature | memory 665.6 MHz after the first token and after the answer, GPC 306 MHz; 33.5 °C at most |

The reason on serial was `its mark is 0x5a082400, wanted 0x5a082431`. The report read the same mark a little later: 0x5a082431, right. No error flag, the registers of the shader units 0, weights, guards and the memory between the results unchanged, the channel stopped after 22.8 ms, and the board switched itself off as intended.

**The cause was ours: the CPU read the mark in four pieces.** `View::word` put a word together from four reads of a byte, the lowest first. Before the launch the word was 0. The GPU wrote it between the first and the second of these reads, so the CPU had one byte of the old word and three of the new one. The image shows the same: one loop with `ldrb`, and the look for the mark goes through it. 0x5a082400 is exactly that mix and was never in memory. The GPU did nothing wrong. No test could see it, since the simulator and the stand-in in QEMU write only while the CPU is inside a call to them, never between two reads.

**Now a word is one read of 32 bits,** which for an aligned place gives the word before or after a write and nothing between (single-copy atomic on AArch64). There is no way left in `View` to read a word that is not aligned: it gives `None`, which a wait takes for a failure. **What a mark must be is as strict as before:** 0 means "not yet", the number means "ended", and everything else ends the step at once. It is not read again to see whether it gets better. A test lets a second thread switch a word between 0 and a mark while the first one reads. The old code failed it in 100 of 100 runs of a plain `cargo test`, which does not optimise. A copy of both loops, optimised, was caught in 46 of 50 runs, and with one processor for both threads in 5 of 50; the new one in none.

**How it can happen at all is inferred.** The wait drops the line from the CPU's caches before each look, so the four bytes normally come from one fill of the line. For a mix the line must change between two of the reads, so the GPU's write seems to reach or drop a line that the CPU holds, although the page tables say that it goes beside the CPU's caches. About 129,200 launches were waited for with a look every 20 us before one was caught. If a mark arrives at a random moment, the time between the first and the last of the four reads was then about 0.2 ns, below 0.9 ns with 95 % certainty: a CPU cycle or less. The change does not depend on that: one aligned read cannot mix two values. Two things follow. All cache maintenance stays. And a line in the cache does not make two reads agree, so nothing may be judged by one read and told, or forgiven, by another

**The same look at everything else that another processor may write** (2026-12-30):

| What the CPU reads | Verdict |
|---|---|
| Marks of launches (`vector_run.rs`), marks A, B, C1, C2 (`channel_run.rs`), also in reports and in `marks_are_there` | Were torn. Whole now, all through `View::word`. `marks_are_there` looked at lines that the last wait had left in the cache, so a mark that was overwritten later passed until the next look at all memory; it drops them first now. The reports and the last look read a mark up to three times and could print one value and judge another; once now |
| The channel's page: how far the ring was read, its other words | Were torn, and only told. Whole now. **What stays:** the chip's count of entries read and ours of entries filled lie in one line, by the chip's layout, and the CPU writes back the whole line. A count that the chip writes in the moment when the CPU changes the line is lost until the next one, so the page may name too few entries. Nothing is judged by it; the PBDMA's registers in the report are right |
| The time in a launch's report, `time_of` | One read of 64 bits. But the CPU's copy of the line was the one of the last wait, in which the GPU may have been writing. The line is dropped before now. Only told |
| Results, descriptors, banks, what is beside them | Read after the mark and the flushes. Results and descriptors go through `View::word`: whole now. `View::difference` read 8 bytes at once, but on a difference looked a second time byte by byte, and what was right by then counted as never wrong. It now judges what it read first. So does `Contents::difference` around it, which had the same second look, and with it the target of step 6, the bands, the vectors and what lies beside descriptors. Its test, with memory that changes right after the first read, fails with the code before. `vector.rs` counted, told and judged results by up to three reads; one now |
| Method buffer, images, instance blocks, the context's marks of FECS in them | Read after FECS answered or the channel is off, the instance blocks also between launches. Words are whole now. Bit 3 of word 132, which FECS may set, was read first and then expected in a second read of the word; had it come between the two, a good step would have failed. It is left out of one comparison now. Never seen |
| Commands and messages of the PMU in memory | Read after the queue's register says that they are there. The copy is made of whole words now; it was of bytes, and that did no harm |
| Crash dump and trace of the PMU, first bytes of the target | Bytes, for a report only; no number is made of them |
| Guards, memory behind what was handed out | 64 bits at once, judged by the first read |
| Queues and log of the PMU, FECS and GPCCS mailboxes, GSP, error words of the shader units, faults, runlist | Registers, 32 bits at once (`Gpu::read`). There are no error notifiers in memory: decision 11 |
| Memory shared with the power controller (fan, temperature, clocks) | 32 bits at once, count first, then a barrier, then the message (`cooling.rs`, `bpmp.rs`) |
| Doorbell and fan registers, console mailbox | 32 bits at once |

**Proven by this run:** the whole of a timed answer on the GPU with the reference's tokens and logits as near as in QEMU, 169 + 1,312 real products with the CPU's bits, results that feed the next launch, a channel that waits while the CPU compares, and the way out of a failure in the middle of a token. **Not proven:** the other 6,088 products of the second pass, that its logits have the bits of the timed answer's, the checksums after a complete pass, and the watch of 120 s. For all that the second pass must finish. At the pace of this run it takes 16 to 19 s (calculated).

**What the log did not say:** how long nobody had looked after the PMU, since that came only after a pass. A failure of step 10 tells it as well now, up to its last look. And the time of the looks at all memory, which come every 5 s and before a launch, was counted as the CPU's own work; it no longer is.

**The second run on the board,** 2026-12-31, about 06:52 to 06:57 EST, commit c5e1849, from a cold start, attended (`2026-12-31-gpu-step10-run2.log`). **Passed.** The image's SHA-256 was d59ffb8ffd136be23a168d106e7b935e70186e5e065299ccfaa556e24b8e063e, the checksum of the built file, as noted at the visit; the log does not carry it. Steps 1 to 8 and case 1 of step 9 passed as before, the latter with 41 of 41 products and equal bits.

| Part | Seen |
|---|---|
| The CPU's answer, before the GPU is touched | "The capital of France is Paris.", tokens 791, 6864, 315, 9822, 374, 12366, 13 and then the end; prompt 12.39 tokens/s, answer 6.08, on one core |
| Copy of the weights | 704,643,072 bytes filled and checked in 1967 ms; the window from 0x4094d1000; 10779 us for the tables with it |
| The first token, compared | 169 of 169 within the bound, all bits equal, the largest error 0.0834 of the bound, 545 ms; 184 launches of 450 us in the mean and 1614 at most, 256 us beside each, 8.49 GB/s of weights, with the memory at 204 MHz |
| The timed answer | the same 7 tokens and then the end, 7,400 products in 7,520 launches, 4334 ms in all |
| Its speed | prompt 37 tokens in 3471 ms, 10.66 tokens/s; answer 7 steps in 824 ms, 8.49 tokens/s |
| Its launches | 244 us each in the mean, 1597 at most, 230 us beside each; 12.86 GB/s of weights |
| Its logits | 0.000046, 0.000056, 0.000082, 0.000055, 0.000061, 0.000037, 0.000076 and 0.000055 at most from the CPU's, after the prompt and after each step |
| The second pass | 7,400 of 7,400 products compared in 17398 ms, all within the bound, all with the CPU's bits, the largest error 0.0834 of the bound. 17413 ms in all; 7,520 launches of 241 us in the mean and 728 at most, 233 us beside each; 12.98 GB/s of weights. Its logits have the bits of the timed answer's at all 8 positions |
| After it | the channel off after 221 us; the weights in the window as written, looked at in 208 ms; method buffer, the memory of step 6, the context's memory, code, constants, inputs, results and guard bands as they must be; error words not seen: 0 |
| Looks after the PMU | at most 23432 us between two, and that while the CPU worked for itself: between looks 5 and 6 after launch 7946, in the answer |
| The channel's page | says it has read 108 entries of its ring |
| Rates | GPC 306 MHz and GPUSYS 918 MHz throughout. Memory 204 MHz after step 9 and after the first token, 665.6 MHz after the answer and at all looks in the second pass, 204 MHz again in the watch |
| Temperature | 32.8 °C at most in the CPU's answer, 35.4 °C at most in step 10, 37.8 °C at most in the whole log. Fan at full speed, 6,184 rpm or more. 279 heartbeats, none missing |
| The watch of 120 s | guard bands and the 4 MiB behind unchanged at each of 12 looks; PMU boot ROM 0x3, FECS ready word 0x1 and error word 0x0 at its start and its end; then `DONE` |

**Proven by this run:** what the first run left open. All 7,400 products of a pass have the CPU's bits, the pass's logits have the bits of the timed answer's, the checks after a complete pass hold, and nothing changes in 120 s after it. Step 10 waited for 15,224 launches without a torn mark. That fits the fix and does not prove it: the old code was caught once in about 129,200 launches.

**Not shown by it:**

- **The whole model on the GPU.** Embedding, norms, rotary positions, attention, activation, cache and the choice of each token ran on the CPU.
- **The products of the timed answer themselves.** Nobody compared them. Equal logits speak against any fault that changes a logit; a very small one can be rounded away before, and 171 products reach no logit at all.
- **Power.** Nothing was measured. Task 8.1 stays open.
- **The GPU at more than 306 MHz,** of the 918 that the clock allows. The memory rate was not ours either: the power controller chose 204 and 665.6 MHz.
- **More than one run, prompt or model.** One boot, one question, 8 positions.
- **The tree as it is now.** The board ran the image of c5e1849. The merge after it changed how `uefi_files.rs` takes a pointer from UEFI, with the same results, and that code has run in QEMU only.

*Alternatives:* norms, attention and activation on the GPU as well: seven more kernels, and at this context they are about a tenth of the time. The weights in the file's order: needs a cached input and `shfl`, both new on the board.

## Risks / Trade-offs

- **A register access stops the board** → power and clocks first, any refusal ends the step, two locks on registers, a `>>` line before each new part, a person with a hand on the power.
- **A stray GPU write damages the running kernel,** including the temperature monitor → decisions 7 and 9, guard bands, one copy before anything larger. What remains: undetected damage. The chip's own limits (99 °C slow, 105 °C off by the firmware's settings) do not depend on our kernel.
- **Signed firmware is refused or hangs** → step 0 as baseline; every result word printed; the board is switched off instead of guessing on.
- **Values differ between Nano and NX** → layout, WPR1, channel units and sizes are read from the chip; no traced tables. EwokOS's NX report covers another firmware release.
- **EwokOS and SLM-OS may be wrong in places** → they already contradict each other on the reset, on caches and on what UEFI leaves. NVIDIA's own MIT files decide; where those are silent, the board does.
- **The supply cuts out under load** → the board goes dark or resets, and with it the fan; rates rise one at a time and only after a measurement, 35 W ceiling.
- **Rust moves a barrier, or a nightly update breaks a kernel** → the rules in decision 13, a pinned compiler, tests on the PC's GPU, `nvcc` for a kernel that cannot be saved.
- **The licences exclude or disclaim critical use** → exclusion recorded here and in the board guide; the kernel prints it once per boot, right before it starts the first signed program.
- **The kernel spends long in the GPU steps** → every wait runs the temperature check; total limits per step.
- **The mapper changes the live page tables** → only empty to valid, all checked first, tested in QEMU.

## Migration Plan

1. Nothing changes without the new build feature, and nothing in a GPU build without the step file.
2. Group 1 is merged and shown on the board first. Each later group lands on its own.
3. Back out: remove `\gpu\step.txt` from the stick, or start the older image.
4. After this change: an EL2 layer that alone may write GPU page tables and registers would give the containment the system MMU cannot. That is unproven and belongs to its own change.

## Open Questions

- Owner: is there a meter for the 19 V side? Needed only for rates above 408 MHz or a higher memory rate, unless L4T's sensors are used.
- Later: terms and GA10B support of an open assembler.
- Board: everything under "What is not known".
