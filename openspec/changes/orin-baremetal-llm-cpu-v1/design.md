# Design: a language model on the bare Orin, CPU only

## Context

See `proposal.md` for why. What is known on 2026-12-28:

| Fact | Evidence |
|---|---|
| The board has 15,915 MiB of memory free after UEFI, in 12 regions; the first and only one the heap uses has 976 MiB after its offset | Boot log |
| Granite 4.0 350M gives the reference answer on CPU with our own code, with 722 MiB in use, 672 of them weights | `docs/benchmarks/granite-cpu-m0.md` |
| That code needs an operating system in few places: memory-mapped files, reading `config.json`, and threads in one function. Tokenizer, templates, sampling and the generation loop are `no_std` | Source |
| A decode step is about 350 million multiply-adds | Same benchmark |
| Fan, temperature limits, the work gate and the live panel work on the board | `orin-thermal-fan-v1`, `boot-splash-branding-v1` |
| There is no Ethernet, NVMe or USB driver in the kernel | Source |

Not known: the clock speed of the CPU cores under UEFI, how fast UEFI reads from USB, and how warm the chip gets when several cores work. One busy core added about 0.8 °C.

**Models that load with today's code** (dense Granite 4.0, BF16, Apache-2.0, size of the weights):

| Model | Weights | Fits |
|---|---|---|
| 350M | 0.70 GB | yes; the target for the demonstration |
| 1B | 3.26 GB | yes, in one file on FAT32 |
| Micro (3B) | 6.81 GB | yes, in several files; FAT32 allows less than 4 GiB each |

gpt-oss-20b (Apache-2.0, 13.76 GB) would leave about 2 GB of the board's memory. It needs a mixture-of-experts graph, a 4-bit weight format and another tokenizer and chat format, none of which exist here. It is not part of this change; see "After this change".

## Goals / Non-Goals

**Goals**
- By 2026-12-31: the board, started from the stick, answers a prompt with Granite 350M on serial and on the screen.
- Then faster, then larger models, each step leaving a working demonstration.

**Non-Goals**
- GPU (`orin-ga10b-compute-v1`), network serving, typing a prompt on the board, storage drivers.
- The full operator contract. Only its most important kernel is written here, behind one function that `llm-operator-contract-v1` can take over.

## Decisions

### 1. UEFI reads the files; the kernel gets them in memory
Find the volume through the loaded-image protocol, read `\model\*` with the simple file system protocol into pages from `AllocatePages` as loader data, close, then leave UEFI. Loader data is not free memory in UEFI's last map, so the heap cannot take it. UEFI still runs the fan meanwhile. Reads go in pieces of 16 MiB with progress on serial, because one call has no time limit.

UEFI's five-minute boot watchdog is armed while an image runs, and a large model may take longer. It is set again with every piece (`SetWatchdogTimer`), not switched off, so a read that hangs still ends in a reset with UEFI in charge of the fan.

*Alternatives:* our own USB or NVMe driver (weeks); weights inside the kernel image (a 700 MB image, and one build per model).

### 2. SHA-256 manifest beside the files
Finds a damaged stick, not an attacker. Trust in the content belongs to `boot-root-of-trust-v1`. The check runs before leaving UEFI, so that a failure can still free the memory. Only files the manifest names are opened. An earlier draft refused the whole model if another file was there; ignoring such a file is as safe, and lets the licence, or a file some computer adds by itself, lie beside the model.

### 3. Loader: split at the point where a file becomes bytes
`safetensors` keeps its meaning (files, `std`). Its core moves to a new feature without `std`: the reader is generic over what holds the bytes, and `CpuDecoderSession` gets a constructor from parsed config and a weight source, which exists already. The two behave the same because they are the same code.

### 4. Heap: the largest region, not the first
976 MiB are enough for 350M but not for long prompts on larger models. The heap moves to the largest free region of the map. The page tables map all of it already.

The page allocator keeps its tables for 1 GiB, and the heap uses no more than that: weights are not in it, so this is plenty. (Before this change a larger region would have indexed past the tables.) Tables for 64 GiB would add 45 MB to the image.

The allocator for small objects had room for 1 MiB of each size. A tokenizer has about 100,000 strings, and after the first 1 MiB each would have taken a page of its own, never given back. Its slabs are now linked through their headers, with no limit on their number, and allocating and freeing take constant time.

### 5. The first demonstration takes its prompt from a file
`prompt.txt` on the stick, or the reference prompt. This needs no new hardware code. The file is not in the manifest, so that any editor can change it. Its first 2,000 bytes are used, and fewer if that would be more than 512 tokens or three quarters of what the model can hold. An empty file, or one that is not UTF-8, means the reference prompt, and serial says so.

Prompt, answer and speed also go to the screen, into an area of their own below the live panel. The logo is smaller in such a build to make room. Typing over serial needs the receiving half of the serial driver, which does not exist.

### 6. Generation runs in the main flow, with the monitor at every operator
The work gate already calls the temperature check between operators. The same hook prints the heartbeat and refreshes the panel. Generation runs once after boot, then the idle loop.

Three things follow from how the board is watched:

- **A prompt goes through the model at most 16 tokens at a time.** One operator over a whole prompt takes as long as the prompt is long, and the monitor waits for it. In pieces, no operator grows with the prompt except the attention over the cache. The logits are bit for bit the same. How many tokens follows from the model's sizes: no layer may take longer than the output head, which always computes one row. That is 16 for 350M and 6 for Micro.
- **Loading is watched too.** The tokenizer calls the monitor every 4,096 entries, the model for every layer and every 256 positions of its rotary tables. Without that, 350M kept the monitor away for 2.2 s in QEMU; with it, for 0.2 s.
- **Generation has a stack of its own**, 1 MiB, filled with a pattern. UEFI's stack is small and has no guard page. The end of ours is checked before every operator; the first runs used 11 KiB.
- **Memory is checked before, not during.** The runtime cannot report a failed allocation; it panics. So the kernel works out from the model's sizes how much heap an answer may need, and refuses if there is less. For the tokenizer this is a measured factor, so a file made for it could still end in a panic.
- **Files are parsed within limits.** `config.json`, the shard index and the header of the weights may have 1 MiB each, `tokenizer.json` 16 MiB, and all parsers stop at 64 levels of nesting. Without the last, a short file of brackets would overflow the stack between two checks. A reason that quotes a file is cut to 300 printable characters.

The answer goes to serial as it is produced. Any other output gets a line of its own, and control characters show as "?", so a model cannot pretend to be the kernel. At the end the answer is repeated in one piece.

### 7. Speed in three steps, each measured
1. `opt-level = 3` for `onnx-rt` alone in this image; the workspace builds for size.
2. A NEON dot product over BF16 weights. The plain loop adds one product at a time and waits for each; NEON can do several times that. The order of additions changes, so results differ in the last bits: tolerance as in M0 (0.05 on logits), and the reference tokens must match. One row of weights now serves all tokens of a prompt piece, so the weights come from memory once and not 16 times.
3. More cores: PSCI `CPU_ON` for cores of the same description, each with its own stack, our page tables and vectors, and interrupts off. They only compute: no heap, no console, no hardware. The first core hands out rows, works too, and waits with a time limit. This is the "AMP" model of the project, not SMP.

Step 3 is the riskiest and comes last. The demonstration does not depend on it.

### 8. Tested in QEMU first
CI uses the tiny Granite from the test fixtures. The real 350M model runs in QEMU on the development PC before it runs on the board, with the same files.

### 9. More cores: started by PSCI, handed whole rows, and nothing else

Written 2026-12-31 for task 5.3, before any of its code. Built the same day; where the code is not what the plan below says, **As built** near the end of this decision says so, and counts. It fills in step 3 of decision 7 and is the plan for stage S5 of `orin-llm-speed-v1` (its decision 8). Tested in QEMU only until task 5.4.

**What the code is today** (paths from the repository root)

| Fact | Where |
|---|---|
| The answer runs once, on one core, in the main flow, and says "on 1 core" on serial and on the panel | `arch/aarch64/src/llm.rs:7`, `:423-429`, `:435-443`; called from `arch/aarch64/src/lib.rs:489-490` |
| Almost all of its time is one function: each output is the dot product of one input row with one weight row | `onnx-rt/src/model_loader/cpu_decoder.rs:857-895`, `dot.rs:8-27` |
| On a host that function already shares the weight rows among threads. Without `std` the same call computes all of them on the caller | `cpu_decoder.rs:810-842`, `:845-855` |
| The host's sharing gives the bits of one thread: a result of `dot` "depends on the two rows and nothing else" (`dot.rs:8-10`), and a thread only decides which core works a row out. The test with 5 threads compares the two (`cpu_decoder.rs:1502-1523`). The test named for 1, 3 and 16 threads never leaves the calling thread: its product is below `PARALLEL_THRESHOLD` (`:1457-1499`, `:82`, `:886`) | Read, not run |
| The host's threads allocate (one buffer each, copied back) and are made for each product. Neither is possible here | `cpu_decoder.rs:819-841` |
| The heap has no lock | `kernel/src/mem/global.rs:36-39` |
| The fault report, the end of a fatal error, the console and the fan all say "one core" and keep their state in plain statics | `arch/aarch64/src/exceptions.rs:409-420`, `cooling.rs:332-350`, `tegra234_uart.rs:295`, `uefi_el1.rs:731-737` |
| A fatal error ends in `cooling::end_fatal`: fan to full speed and halt, or power off if there is no fan or the GPU was changed | `cooling.rs:341-384`; reached from `exceptions.rs:478-481`, `uefi_el1.rs:798`, `lib.rs:563-577` |
| The first core drops from EL2 to EL1 on UEFI's page tables and programs every EL2 and EL1 register itself. With `HCR_EL2.E2H` set it stays at EL2 without a tick, and then no answer is attempted at all | `uefi_el1.rs:462-701`, `:104-108`; `lib.rs:483-490` |
| `PSCI CPU_ON` exists as a function that always uses `smc`, and nothing calls it. The method is read from the device tree only for switching off, and only on a Tegra234 | `interrupts.rs:342-364`; `cooling.rs:83-100`, `:307-318` |
| Work is refused ("no new work") or stopped ("all work stops") through one word that the monitor writes at operator boundaries | `sched-types/src/work_gate.rs:80-86`, `:226-233`; `heat.rs:182-187`, `:222-231` |
| The project's model is AMP: core 0 for the system, the others for parts of one operator | `docs/scheduling-model.md:60-67`. The run queues of `kernel/src/sched/executor.rs` are not used on the other cores |

**What was looked up** (2026-12-31)

| Claim | Source |
|---|---|
| `CPU_ON` is function `0xC400 0003` with the target's MPIDR affinity fields (bits 39:32 and 23:0, all else zero), a physical entry address and a context value that the core finds in `x0`. Answers: 0 success, -2 invalid parameters, -3 denied, -4 already on, -5 on pending, -6 internal failure, -9 invalid address. It returns before the core runs; how the caller sees that the core is up is the caller's business | The PSCI document, sections 5.1.4, 5.2.2 and 5.6.2: [Arm DEN0022](https://developer.arm.com/documentation/den0022/latest), read in [this copy of issue E](https://www.scs.stanford.edu/~zyedidia/docs/arm/psci.pdf). Arm's own page was not reached |
| The core enters at the highest non-secure exception level in use: EL2 if `SCR_EL3.HCE` is set, else EL1, also when the caller was at EL1. On entry the stage 1 MMU and the caches are off, D, A, I and F are masked, the stack pointer is that level's own, and "from the point of view of the caller the caches must be clean and coherent with main memory" | The same, sections 6.4.1 and 6.4.3 |
| Trusted Firmware-A picks EL2 or EL1 for the new core from `SCR_EL3.HCE` | [`psci_common.c` of v2.10](https://github.com/ARM-software/arm-trusted-firmware/blob/v2.10.0/lib/psci/psci_common.c), lines 831-865. Which version the Orin runs was not looked up |
| The `/psci` node must have `method`, `"smc"` or `"hvc"`. With `"arm,psci-0.2"` or `"arm,psci-1.0"` in `compatible` the function numbers are the standard's | [Linux binding `psci.yaml`](https://www.kernel.org/doc/Documentation/devicetree/bindings/arm/psci.yaml) |
| QEMU's `virt` answers PSCI itself: by `smc` if the guest has EL2 (`virtualization=on`), else by `hvc`. It starts a new core at EL2 if the guest has EL2, else at EL1, whatever level the caller was at. It reports PSCI 1.1 | QEMU 9.2 sources: [`virt.c`](https://github.com/qemu/qemu/blob/v9.2.0/hw/arm/virt.c) lines 2164-2175, [`psci.c`](https://github.com/qemu/qemu/blob/v9.2.0/target/arm/tcg/psci.c) lines 92-93 and 134-152. The image `sai-ovmf26-dtc` has QEMU 10.2.1; its own device trees were dumped and say `method = "smc"` with `virtualization=on` and `"hvc"` without, eight `cpu@N` nodes for `-smp 8`, each with `reg = <N>` and `enable-method = "psci"` |
| QEMU without KVM does not sleep in `wfe`: it yields and comes back | [`op_helper.c`](https://github.com/qemu/qemu/blob/v9.2.0/target/arm/tcg/op_helper.c) lines 466-476 |
| Linux sets up each further core itself before the MMU goes on: local TLB invalidation, `CPACR_EL1`, `MAIR_EL1`, `TCR_EL1`. It gives a core 5 s to appear | [`proc.S`](https://github.com/torvalds/linux/blob/v6.12/arch/arm64/mm/proc.S) lines 452-471, [`smp.c`](https://github.com/torvalds/linux/blob/v6.12/arch/arm64/kernel/smp.c) lines 143-144 |
| Caches are invalidated by the hardware at reset on ARMv8-A cores, and FP needs `CPACR_EL1.FPEN` | [Arm DAI 0527A](http://classweb.ece.umd.edu/enee447.S2021/baremetal_boot_code_for_ARMv8_A_processors.pdf), sections 4.3.1 and 5.3 |
| On the board the first core is a Cortex-A78AE with `MPIDR_EL1 = 0x81000000`, and our `smc` from EL1 reaches the firmware: `SYSTEM_OFF` switched the board off on 2026-12-27 | `docs/jetson-orin-uefi-boot.md:301`; `orin-thermal-fan-v1`, task 3.7 |

Not confirmed against Arm's own text in this session: that the TLB's content, `CPACR_EL1` and the rounding and flush fields of `FPCR` are unknown after a reset. The design does not rest on it either way: each of them is written before it is used.

**The rules**

1. A boot that asks for no further core runs none of the new code but this: the look for the stage file before UEFI is left, which says nothing when there is no file or no `cores` line, and one load of a flag in the panic handler and in `end_fatal`. Its serial log has no `[smp]` line and is otherwise today's.
2. With more cores asked for, the answer on one core runs first, exactly as today. Only then are cores started, and the same question is answered again on all of them. The second answer's logits must have the bits of the first's.
3. A worker computes rows that core 0 hands it. It has no heap, no console, no interrupt, no timer, no device, no firmware call. Core 0 keeps the tick, the console, the temperature and the generation loop.
4. Whatever a worker did wrong, core 0 says it, with the core's number.

**When cores are asked for.** By the line `cores N` of the stage file that `orin-llm-speed-v1` plans beside the step file (its task 1.4 and migration plan), 1 to 8. Its reader is built with `llm` alone too. If that task has not landed when 5.3 is written, 5.3 lands the reader with this one line. Without the file or the line: one core. In the QEMU tests the file is on the test's disk like `prompt.txt`.

**Checks before a core is started**, each with its line; any failure means "one core", not an error:

| Check | If not |
|---|---|
| The kernel runs at EL1 with a tick. (At EL2 there is no answer today, so there is nothing to share) | not reached |
| `/psci` exists, is compatible with `arm,psci-0.2` or `arm,psci-1.0`, and `method` is `smc` or `hvc` | `[smp]  No further cores: the device tree has no PSCI of version 0.2 or later` |
| The method is not `hvc` when we came from EL2 ourselves: the call would end in our own EL2 vectors | `[smp]  No further cores: the device tree says hvc, but nothing is above this kernel` |
| `PSCI_VERSION` (`0x8400 0000`) by that method answers 0.2 or more | `[smp]  No further cores: PSCI answers version 0x…` |
| `/cpus` has `#address-cells` 1 or 2 and enabled children with `device_type = "cpu"` and `enable-method = "psci"`; our own `MPIDR_EL1` affinity is among their `reg` values | `[smp]  No further cores: the device tree does not list this core (0x…)` |
| At least one other such core | `[smp]  Asked for 4 cores. Device tree: 1 core. The answer stays on 1 core` |

The workers are the first N-1 other cores in the device tree's order. No other core is taken in place of one that fails. `smallaios_kernel::fdt::Fdt::find` (`kernel/src/fdt.rs:94`) visits every node, which is enough to list them.

**The record of a core.** One static array of eight, `repr(C)`, 128 bytes apart so that no two cores write the same cache line, offsets checked at build time because assembly uses them.

| Part | Fields | Written by | Read by |
|---|---|---|---|
| start | stack top, `TTBR0_EL1`, `TCR_EL1`, `MAIR_EL1`, `SCTLR_EL1`, `CPACR_EL1`, `FPCR` (all copied from core 0's own registers), address of the worker's vectors and of its Rust entry, its number | core 0, before `CPU_ON`, never again | the entry code, with the MMU still off |
| report | `MPIDR_EL1`, `MIDR_EL1`, entry level, `FPCR` as set, `ID_AA64ISAR0/1_EL1`, `ID_AA64PFR0_EL1` | the worker, once | core 0, after `state` says online |
| fault | level, vector slot, `ESR`, `ELR`, `FAR`, `SPSR`, `x30`, `sp`; or file and line of a panic | the worker's vectors or panic path | core 0, after `state` says so |
| live | `state`, `done`, `rows` | see below | |

Core 0 cleans the start part and the entry code to memory (`cache::clean`, `arch/aarch64/src/cache.rs:36`) before `CPU_ON`: the new core reads both with its MMU and caches off. QEMU has no caches, so this is not tested before the board.

**Every atomic and its ordering**

| Atomic | Writer | Reader | Ordering, and why |
|---|---|---|---|
| `state` | core 0: off → starting, starting → abandoned (compare-exchange). Worker: starting → online (compare-exchange), online → faulted, panicked or retired | both | Stores `Release`, loads `Acquire`, exchanges `AcqRel`/`Acquire`. Each store publishes plain fields written just before it: the start part, the report, the fault. The vectors store it with `stlr`, which is what `Release` compiles to. Exactly one of "online" and "abandoned" wins |
| `JOB.seq` | core 0 | workers | `Release` / `Acquire`. Publishes the job's plain fields. Followed by `dsb ishst; sev`: without the barrier the wake-up could overtake the store, the worker would look, see the old number and sleep (Linux's `dsb_sev` has the same reason) |
| `done` (one per core) | that worker | core 0 | `Release` / `Acquire`. Publishes every result the worker wrote into the output. Core 0 reads the output only after it |
| `JOB.stop` | core 0 | workers, once for each weight row | `Relaxed` both. It carries no data; a late look costs one row |
| `JOB.retire` | core 0 | workers, when idle | `Relaxed`, with `sev` |
| `rows` (one per core) | that worker, after each weight row | core 0, for the report of an overrun | `Relaxed`. A count for a message |
| `STARTED`, `TRUSTED` | core 0 | fatal paths; `lend` | `Release` / `Acquire` |

The gate's own word stays `SeqCst` and only core 0 touches it. A worker never calls `work_gate`.

**The job.** One static. Fields: the two words of a `&(dyn Fn(usize, &Lane) + Sync)`, its lifetime erased; which part each core takes, or none. Core 0 writes them only when `done == seq` holds for every online core, which is the invariant that makes the plain fields safe: a worker reads them only after it has seen a new `seq`, and has stopped reading when it stores `done`. Every online worker acknowledges every `seq`, also when it has no part. The erased lifetime is sound because `lend` returns only when all have acknowledged, or never.

`lend(parts, job)` on core 0, with nothing allocated:

1. If the cores are retired or no longer trusted, or the gate refuses new work: say so once and return "alone". The caller then computes every row itself, as today.
2. Write the fields, clear `stop`, publish `seq`, wake.
3. Compute part 0.
4. Wait: look at every online core's `state` and `done`. Once a millisecond call `Work::boundary` (`work_gate.rs:173-176`), which runs the monitor, so heartbeat, temperature and panel go on. All done: return.
5. A stop from the gate: set `stop`. Workers leave at the next weight row and acknowledge. Return "stopped" with the gate's reason; the answer ends as it does today (`llm.rs:465-467`).
6. 2 s after core 0 finished its own part and a worker has not acknowledged: set `stop`, give 100 ms more. Acknowledged: the product is thrown away, the answer ends with "core N overran", the cores are not trusted again in this boot, and the kernel goes on to its idle loop. Not acknowledged: fatal.
7. A core's `state` says faulted or panicked: fatal.

The limit counts from the end of core 0's own part, which is as large as a worker's. So a slow machine (QEMU on a loaded PC) lengthens both, and 2 s remains the spec's limit for one operator.

A worker that does not reach its next row cannot be reached at all: it has no interrupt. That is the one case that must be fatal, since core 0 cannot give the output back to its owner while somebody may still write to it.

**How a worker waits.** It compares `seq` with the last one it served. Equal: it looks for at most about 20 us, then executes `wfe` and looks again. `wfe` sleeps until any core executes `sev`, and returns at once if the `sev` came between the look and the `wfe`, so no wake-up is lost. `wfi` would need an interrupt, so a redistributor and a CPU interface for each core: more hardware state for no gain. Spinning alone keeps seven cores hot while core 0 runs the tokenizer and the other operators. The event stream of the timer is left off: a lost wake-up would be a fault of ours, and the time limit shows it instead of hiding it. The 20 us are a first value; the board decides.

Timer interrupts are masked at their source on a worker (`CNTV_CTL_EL0`, `CNTP_CTL_EL0`), because a pending interrupt ends `wfe` even when it is masked at the core.

**The split.** `CpuProducts::multiply` keeps its loop: for each weight row `o`, for each input row `r`, `out[r][o] = dot(x[r], w[o])`. With `n` cores taking part, `per = ceil(out_width / n)` and part `i` is the weight rows `i * per ..  min((i + 1) * per, out_width)`, as on the host (`cpu_decoder.rs:818-821`); empty parts are left out. Core 0 takes part 0. Each result is one call of the same `dot` with the same two rows, so no sum changes its order, whichever core works it out and however many there are.

Three things have to be equal on all cores for that, and each is checked when a core reports: the same `MIDR_EL1` and feature registers as core 0 ("cores of the same description", decision 7), and the same `FPCR`, which the entry code sets from core 0's. A core that differs is left out and named.

Results go straight into the caller's output (task 7.1 of `orin-llm-speed-v1`). With more than one input row a part is not one piece of memory: it is columns `first..first + count` of every row. So the kernel loop writes through a pointer with a stride, not through a slice, with this invariant on its `unsafe` block: parts are disjoint ranges of weight rows; a cell `(r, o)` is written by the one core whose part holds `o`; nobody reads the output before every core has acknowledged. One core alone keeps today's call.

Shared are products of at least `PARALLEL_THRESHOLD` multiply-adds (2^20, `cpu_decoder.rs:82`), a field of the session from now on. For Granite 350M that is q, o, the MLP and the head; k and v (256 x 1024) stay on core 0. The tiny test model has no product that large, so a test flag sets the threshold to 0. The right value for the board is measured in task 5.4.

Where it lives: `onnx-rt` gets a small trait beside `MatrixProduct` (`products.rs:23`), "run these parts, each on one core, and tell me how it ended", and a session takes an implementation of it (`with_helpers`). The kernel's implementation is the new `arch/aarch64/src/cores.rs`. A host test implements it with threads. `llm-operator-contract-v1` can move it behind its back-end boundary later.

**Entering a worker.** `CPU_ON(affinity, entry, record)`, by the device tree's method. The entry code is assembly, position independent, uses no stack until it has set one, and reads only `x0` and the record:

- At EL2 (the Orin; QEMU with `virtualization=on`): what `uefi_el1.rs:601-653` does for core 0, less everything that is not this core's own. `SCTLR_EL1` to "MMU off" first; timers masked; `VTTBR_EL2` 0; `HCR_EL2`, `CNTHCTL_EL2`, `CNTVOFF_EL2`, `CPTR_EL2`, `HSTR_EL2`, `VPIDR_EL2`, `VMPIDR_EL2`, `MDCR_EL2` as there (`el2.rs:13-45`); `VBAR_EL2` to the workers' EL2 vectors and `TPIDR_EL2` to the record. Then the EL1 regime from the record: `MAIR_EL1`, `TCR_EL1`, `TTBR0_EL1`, `TTBR1_EL1` 0, `CPACR_EL1`, `MDSCR_EL1` 0, `CNTKCTL_EL1` 0, `VBAR_EL1`, `TPIDR_EL1`; `tlbi alle1` twice with barriers (the A78AE erratum of `uefi_el1.rs:640-651`); `SCTLR_EL1` with the MMU on; `SP_EL1`; `eret` to EL1h with D, A, I and F masked.
- At EL1 (QEMU without `virtualization=on`): the EL1 regime as above with `tlbi vmalle1`, then the MMU on, in place. That works because the tables map this code at its own address.
- At any other level: nothing can be reported from there. The core stops, and core 0 sees a core that did not start.

Not done for a worker: no walk and no patch of the page tables (core 0 did both, once), nothing at the interrupt controller, no console. The tables are core 0's: after a worker is online core 0 changes no mapping that exists. New mappings need no invalidation. The cores are retired before the GPU steps, which do change mappings.

In Rust the worker writes its report, sets `FPCR`, and exchanges `state` from starting to online. If core 0 has given up on it meanwhile (abandoned), it parks in `wfi` for good and never touches a job.

**Stack.** 64 KiB for each worker, static, filled with a pattern by core 0. The answer's whole runtime used 11 KiB of its stack (decision 6); a worker runs one closure. There is no guard page, as for the generation stack, so core 0 looks at the lowest 2048 words (16 KiB; 512 words until the review, see "After two reviews") of each after every shared product, and a changed word is fatal (`llm.rs:104-109` does the same for its own). The most that any worker used is printed at the end.

**Exceptions on a worker.** A worker has vector tables of its own, one for EL1 and one for EL2, 16 slots each, all doing the same and using no stack: store the level, the slot and the fault registers into the record that `TPIDR_ELx` points to, store "faulted" into `state` with `stlr`, then `wfi` in a loop. So core 0's tables, its 800-byte frame (`exceptions.rs:24-41`) and its fault report stay untouched, a worker whose stack is gone can still say so, and nothing a worker does at a fault touches the console or the fan. There is no interrupt to dispatch and no system call to serve on a worker.

A panic in a worker reaches the one panic handler (`lib.rs:563-577`). It asks first whether cores were started and whether this is not core 0 (by `MPIDR_EL1`): then it stores file, line and "panicked", and parks. The heap gets the same question, in every image with more cores, and panics if a worker allocates or frees.

**Fatal errors.** Core 0 prints, sets `stop` and `retire`, and calls `cooling::end_fatal`, so the board's rule is the one-core rule: fan to full speed and halt; power off if there is no fan or the GPU was changed. `end_fatal` itself starts by telling the workers to stop, so a fatal error of core 0 stops them too. It waits at most 100 ms for them and says how many answered.

**What is printed**

| Case | Serial |
|---|---|
| Start | `[smp]  Asked for 4 cores. Device tree: 8 cores, PSCI 1.1 by smc` |
| A core starts | `[smp]  Core 1 (0x100) runs after 3 ms, entered at EL2` |
| The firmware refuses | `[smp]  Core 2 (0x200) NOT STARTED: the firmware answered -4, already on. Left out` |
| No sign of life | `[smp]  Core 3 (0x300) NOT STARTED: nothing from it in 2000 ms. Left out` |
| Another kind of core | `[smp]  Core 3 (0x300) LEFT OUT: FPCR 0x… is not core 0's 0x…` |
| Result | `[smp]  3 cores compute: 0, 1, 2. Rows are shared from 1048576 products on` |
| Fault | `[smp]  FATAL: core 2 (0x200) faulted at EL1, slot 4: esr=0x… (data abort, same level) elr=0x… far=0x… spsr=0x… lr=0x… sp=0x…`, then `[smp]  The answer is not used. 2 of 2 other cores stopped`, then the lines of `end_fatal` |
| Panic | `[smp]  FATAL: core 2 (0x200) panicked at onnx-rt/src/…:123` and the same two |
| Stuck | `[smp]  FATAL: core 3 (0x300) did not stop within 2100 ms: 17 of 128 rows of model.layers.5…` and the same two |
| Overrun that stops | `[smp]  Core 3 (0x300) overran 2000 ms and stopped at row 17 of 128. No more rows are shared in this boot`, then `[llm]  No answer: …core 3 overran` |
| All work stops | the monitor's `WARNING: all work stops, too-hot`, `[smp]  All work stops: 3 cores idle after 40 us`, `[llm]  Answer ended early: stopped, too-hot` |
| No new work | the monitor's `WARNING: no new work, too-hot`, `[smp]  No new work, too-hot: the rest of this answer on 1 core` |
| The answer | `[llm]  Answer: 7 tokens, 7 steps in 512 ms, 13.67 tokens/s, on 4 cores`, or `…, on 4 cores until step 3, then on 1 core` |
| The comparison | `[llm]  Logits: 8 positions have the bits of the answer on 1 core`, or `[llm]  WRONG: logit 5120 at position 3 is 0x… on 4 cores and 0x… on 1 core`; and for each answer `[llm]  Logits sha256: …` |
| Nobody came | `[smp]  No further core computes. The answer stays on 1 core` |
| Who computed | `[llm]  Products shared with other cores: 1296 of 1296 that are large enough`, `[smp]  Rows of shared products by core: 0: 704, 1: 704, 2: 0, 3: 704`, and if fewer wrote rows than were started `[llm]  4 cores were to compute, and 3 cores did` |
| `cores 1` in the stage file | `[llm]  Logits sha256 on 1 core: …` after the answer, and nothing else |
| Stack | `[smp]  Most stack used by a worker: 2 KiB of 64 KiB` |
| Before a GPU step | `[smp]  3 cores retired: one core while the GPU works` |

On the panel the line that says "on 1 core" today says `13.67 tokens/s, on 4 cores (1 core: 6.08). The prompt took 1.2 s`. A wrong comparison shows there as well.

**Heat.** "All work stops" reaches the workers through `stop`, within one weight row after core 0's next look, which is at most a millisecond apart while it waits and one part of a product while it computes: no later than today's one operator. "No new work" lets a running answer finish today (`work_gate.rs:226-228`). That stays, but it finishes on core 0 alone: no further product is handed out in that answer, also if the gate opens again. The bits do not change, and the line of the answer says where the cores left. If the monitor stays away or work does not stop, the timer interrupt on core 0 switches the board off as today (`heat.rs:337-355`), and that takes every core with it.

**GPU.** Untouched. Before `gpu::run` (`lib.rs:491-492`) the cores are retired: they park in `wfi` and no job is published again, so the rule of one core while the GPU works holds for the compared pass too, which computes on the CPU. Nothing here ever computes in place of the GPU.

**Tests in QEMU** (task 5.3, and task 7.2 of `orin-llm-speed-v1`). A new script beside `scripts/test-llm.sh`, same image and flags mechanism (`cooling_test.rs:8-36`). The device tree is dumped with the same `-smp` and `virtualization` as the boot: `test-llm.sh:32-35` dumps it for one core. `<n>` in a flag is a core's number.

| Boot | Machine | Flag or change | Must show |
|---|---|---|---|
| one | `-smp 1`, no `cores` line | | today's log: the reference answer and no `[smp]` line |
| one of eight | `-smp 8`, no line | | the same |
| alone | `-smp 1`, `cores 4` | | "Device tree: 1 core", the answer on 1 core |
| 2, 4, 8 at EL2 | `-smp N`, `virtualization=on` | `cores N`, threshold 0 | PSCI by `smc`, each core "entered at EL2", reference tokens, "8 positions have the bits", the same sha256 in all, "on N cores" |
| 2, 8 at EL1 | `-smp N`, no `virtualization` | the same | PSCI by `hvc`, "entered at EL1", otherwise the same |
| more asked | `-smp 4`, `cores 8` | | 4 cores compute |
| refused | `-smp 4` | a `cpu@9` node added to the tree | "the firmware answered -2", 3 others compute, equal bits |
| does not start | `-smp 4` | `smp-lost@2`: parks before it reports | "nothing from it in 2000 ms", the rest compute, equal bits |
| comes late | `-smp 4` | `smp-late@2`: reports after 3 s | as before, and no line from it afterwards |
| wrong method | `virtualization=on` | `method = "hvc"` in the tree; no `/psci`; only `"arm,psci"` | the refusal's line, the answer on 1 core |
| faults | `-smp 4` | `smp-fault@1`: reads an unmapped address in its third row | the FATAL line with core 1 and a data abort, "The answer is not used", no second "End of answer", and with the Orin's stand-in the fan's last line |
| faults at EL2 | `virtualization=on` | `smp-hvc@1` | "faulted at EL2" |
| panics | | `smp-panic@1`, `smp-alloc@1` | the FATAL line with file and line |
| fails with no job | `-smp 2` | `smp-idle-fault@1` with `llm-slow`: 2 ms after its third product; `smp-end-fault@1`: after the answer | the FATAL line with core 1, in both; never "1 core retired" |
| nobody comes | `-smp 2` | `smp-lost@1` | "No further core computes. The answer stays on 1 core" |
| one by name | `-smp 1`, `cores 1` | | the one-core boot, and the sum of its logits, equal to all others |
| stack | | `smp-stack@1`: writes into its last page | fatal, with the core |
| overruns | `-smp 4` | `smp-slow@1`: 300 ms for each row | "overran 2000 ms and stopped", no answer, heartbeats go on |
| stuck | `-smp 4` | `smp-stuck@1`: never returns from a row | the FATAL line "did not stop" |
| hot | `-smp 4`, Orin's stand-in | temperatures as in `test-llm.sh`'s `hot`, in the second answer | "all work stops", "cores idle after", "Answer ended early: stopped, too-hot", heartbeats go on |
| warm | the same | a temperature that refuses in the second answer | "the rest of this answer on 1 core", the full answer, equal bits, "until step" |
| core 0 fails | `-smp 4` | `brk@` at a new point inside a shared product | the usual `[exc] FATAL`, and "3 of 3 other cores stopped" |
| Granite 350M | `-smp 1, 2, 4, 8`, one boot at a time | none: the real threshold | reference tokens, equal bits in each boot, one sha256 in all four logs |

Host tests, no QEMU: the in-place kernel against the plain loop for 1, 2, 3, 4, 7, 8 and 16 parts, 1 and 16 input rows, widths that do not divide, fewer rows than parts, BF16 and `f32`, random values, every bit equal; `stop` honoured within a row; the parts cover every row once; the device-tree checks and the answers of `CPU_ON` as pure functions.

**The PC.** An idle worker spins in QEMU (`wfe` yields), so eight cores can keep eight host threads busy. All boots with more than one core run with `-accel tcg,thread=single`, which holds a QEMU to one host thread. The boots for 2, 4 and 8 cores run once more with `thread=multi`, one at a time, when the PC is free: only that shows cores that really run at once. At most 4 QEMU at a time in any case.

**What the QEMU tests cannot say**

| Unknown | Resolved by |
|---|---|
| Whether the device tree that UEFI publishes on the board has `/cpus` with eight enabled cores and `enable-method = "psci"`. Its `/psci` method is read and works | The first line of the first board boot. If not: one core, and a new decision |
| Whether UEFI leaves the other cores off | The answer of the first `CPU_ON`: -4 if not |
| That the cores arrive at EL2, and that our EL2 set-up is enough for an A78AE | The line "entered at EL…" |
| Whether the firmware accepts an entry address inside our image | -9 if not |
| That the record and the entry code are in memory when read with caches off | A core that does not start, or starts wrong. QEMU has no caches |
| That core 0 finds a fault that a worker took at EL2, which that worker writes with its caches off. Core 0 reads the fault record again from memory (`dc civac`) once a millisecond while it waits, before it gives a core up, when it counts stopped cores and when it sends them away. In QEMU the state word is always seen first, so that second way is run but decides nothing | A board run with a worker made to trap to EL2; not planned before task 5.4 has shown the cores start at all |
| That a worker's stack never grows past its band. No page below a stack is unmapped (see "After two reviews", 5) | The printed "Most stack used"; 1 KiB in every QEMU boot |
| How long a core takes to start | Printed |
| What `wfe` costs and saves on the board, and the right time to look before it | Speed with 0, 20 and 200 us in task 5.4 |
| The threshold from which sharing pays | The same run |
| Speed. By the calculation of `orin-llm-speed-v1`, stage S5, memory may give all cores together only about 1.3 to 2.7 times what one core reads today | Task 5.4 |
| Power and heat with each core more | Task 5.4, after that change's P0 |
| Whether a parked or idle core should be switched off (`CPU_OFF`) instead | Power readings; not planned |

**As built** (2026-12-31, feature `more-cores` of `arch/aarch64`, off by default)

Where things are:

| Part | File |
|---|---|
| The hand-over: `Pool`, `Lane`, `lend`, `serve`, the split | `sched-types/src/handover.rs`. Not in the kernel crate as planned: `onnx-rt` must use it, and a host program that links the kernel crate gets the kernel's allocator. It sits beside the work gate, and is the one module of that crate with `unsafe` |
| The device tree's and the firmware's part, the stage file's line | `kernel/src/cores/psci.rs`, `stages.rs` |
| The trait for a session, the in-place kernel | `onnx-rt/src/model_loader/products.rs` (`Helpers`), `cpu_decoder.rs` (`fill_in_place`, `set_helpers`, `set_parallel_threshold`) |
| Registers, entry code, vectors, records, the words | `arch/aarch64/src/cores.rs` |
| The second answer and the comparison | `arch/aarch64/src/llm.rs` (`on_all_cores`, `compare`) |
| The QEMU tests | `scripts/test-llm-cores.sh` |

Decisions made while building, which the plan did not make or made otherwise:

1. **The stage file is `\gpu\stages.txt`**, also for an image without the GPU part: "beside the step file" taken at its word. `cores.rs` reads it and knows the one line `cores N`; other lines are left for task 1.4 of `orin-llm-speed-v1`, which may take the reader over. A line `cores` that is not a number from 1 to 8 is said and means one core.
2. **The core that asks need not have `enable-method`.** QEMU gives a machine with one core none. It runs already, so only the others are asked for `psci`.
3. **The record is words, and the state is not in it.** The states are the hand-over's own (`Pool`), 128 bytes apart there; the record holds the address of its state word for the vectors. The start part also carries the EL2 control values and the "MMU off" value of `SCTLR_EL1`, so the entry code holds no constant but the masks. `FPCR` is set by the entry code, before any Rust runs.
4. **The first core gives way while it waits** (`yield`), in `lend`, while a core starts and in the fatal path. On a real core that is nothing. In QEMU with one host thread for all cores it runs the next core at once; without it the first core would spin through its whole time slice and every limit would be eaten by the emulator.
5. **`ICC_SRE_EL2` is not written for a worker.** It uses no interrupt, so nothing of the interrupt controller is touched.
6. **A fault at EL2 is looked for a second time.** The EL2 vectors write with the caches off, so on the board the first core may not see the state they store. Before it says "nothing from it" or "did not stop", it throws its copy of the fault record away (`dc civac`) and reads it again. QEMU has no caches; a build whose vectors do not store the state at all was reported through this path (see the table of broken builds).
7. **The second answer is not printed as text.** Its lines are `Answer tokens on N cores`, `Prompt on N cores`, `Answer: … on N cores`, `Products shared with other cores`, `Longest time between two checks on N cores`, `Logits sha256 on N cores`, and the comparison. There is no second "End of answer". The sum of the one-core answer is printed only in a boot that asks for cores, so a one-core boot's log stays as it was.
8. **"All work stops" names the cores only inside a product.** If the order comes between two products, the session's own check ends the answer as today and no core has a part, so there is nothing to say. Inside a product the line is `[smp]  All work stops: 3 cores idle after 410 us`.
9. **An overrun says rows of the product, not "row 17 of 128"**: `overran 2000 ms and stopped after 0 rows of model.layers.0.self_attn.v_proj.weight`. The lender is not told how many rows a part has.
10. **The cores are retired after the answer in every image**, not only before a GPU step: nothing else lends. `[smp]  3 cores retired`, with `: one core while the GPU works` in an image with the GPU part. A core that does not leave within 100 ms is fatal.
11. **The fatal line is in two parts.** `[smp]  FATAL: …` by whoever found it, then from `end_fatal` itself `[smp]  The answer is not used. 3 of 3 other cores stopped`, or without the first sentence when the first core failed.
12. **Test flags act where a part begins, not at a row.** `smp-fault@N` reads an unmapped address before core N's third part, `smp-slow@N` waits up to 3 s there and listens, `smp-stuck@N` never returns. New: `smp-all` (threshold 0), `smp-fpcr@N` (another rounding mode, to see a core left out), and the word `cores` in the stand-in's list of temperatures, which holds the list until the cores have worked out a product.
13. **Not built: `smp-alloc`** (built after the review: see "After two reviews", 4). The heap has no question for a worker. A worker that allocated would use the heap without a lock; nothing it runs allocates (`dot`, one closure, the wait), and that is read from the code, not tested.
14. **Not tested in QEMU: the refusals of `/psci`.** QEMU writes that node itself, whatever tree it is given (`hw/arm/boot.c`: seen as "PSCI 1.1 by smc" after `method` was changed in the tree). `hvc` with nothing above, no node and version 0.1 are tested on the host only.

Host tests: `sched-types` (10: every part once and on its own core, 20 000 jobs that borrow and return, one of "online" and "abandoned", a stop within a row, an overrun, a core that does not stop, a core that faults, when nothing is handed out, the split), `kernel` (7: the method, versions, the list of cores, the stage file's line), `onnx-rt` with `safetensors` (5: rows in place against the plain loop for 1, 2, 3, 4, 7 and 8 cores through the real hand-over and 16 parts through plain threads, 1 and 16 input rows, widths that do not divide, fewer rows than cores, BF16 and `f32`; the threshold; a stop within a row; the tiny Granite's logits with the same bits on 1, 2, 4 and 8 cores, equal to the recorded ones within their tolerance and with the recorded answer; a missing part that shows in the logits).

QEMU, `scripts/test-llm-cores.sh tiny`, 26 boots, all passing, 95 s with three at a time:

| Boots | Machine | Shown |
|---|---|---|
| `one`, `one-of-8` | 1 and 8 cores, no line | the reference answer, no `[smp]` line, no sum |
| `alone` | 1 core, `cores 4` | "Device tree: 1 core. The answer stays on 1 core" |
| `el2-2`, `el2-4`, `el2-8` | entered at EL2 | "PSCI 1.1 by smc", every core "entered at EL2", every logit equal |
| `el1-2`, `el1-8` | entered at EL1 | "PSCI 1.1 by hvc", "entered at EL1", every logit equal |
| `more`, `fewer` | 4 cores and `cores 8`; 8 cores and `cores 3` | 4 and 3 cores compute |
| `refused` | a `cpu@9` in the tree | "the firmware answered -2, invalid parameters", the others compute |
| `not-a-number` | `cores many` | said, one core |
| `lost`, `late` | `smp-lost@2`, `smp-late@2` | "nothing from it in 2000 ms. Left out", cores 0, 1 and 3 compute; the late one is never heard of |
| `rounding` | `smp-fpcr@2` | "LEFT OUT: FPCR 0xc00000 is not core 0's 0x0" |
| `fault`, `fault-el1`, `fault-el2` | `smp-fault@1` at EL2 entry with the Orin's stand-in, `smp-fault@3` at EL1 entry, `smp-hvc@1` | "FATAL: core 1 (0x1) faulted at EL1, slot 4: esr=0x96000004 (data-abort) … far=0x800000000000", "faulted at EL2, slot 8 … (hvc)", "The answer is not used. 3 of 3 other cores stopped", the fan's last line, no heartbeat afterwards |
| `panic`, `stack` | `smp-panic@2`, `smp-stack@1` | "core 2 (0x2) panicked at arch/aarch64/src/cores.rs:…", "has used its stack down to the last page" |
| `slow` | `smp-slow@1` | "overran 2000 ms and stopped", "No answer: … core 1 overran", heartbeats without a gap |
| `stuck` | `smp-stuck@1` | "did not stop within 2100 ms", "2 of 3 other cores stopped" |
| `first` | `brk@shared` | the first core's own `[exc] FATAL`, "3 of 3 other cores stopped" |
| `hot`, `hot-between`, `warm` | 96 °C inside a product, 96 °C between two, 86 °C | "All work stops: 3 cores idle after … us"; the answer ends early; "the rest of this answer on 1 core", "on 4 cores until step 0, then on 1 core", every logit equal |

Every sum of logits in the suite is the same one, `58b1fb86…f00a`: 34 lines in 22 boots, 12 of them from answers on 2, 3, 4 and 8 cores. With a host thread for each core (`THREAD=multi`, one boot at a time) `el2-2`, `el2-4`, `el2-8`, `el1-2` and `el1-8` pass with the same sum.

Each check was also seen to fail, in a copy with one thing broken:

| Broken | Boot | What the log said |
|---|---|---|
| A worker sums in another order | `el2-4`, `el1-2` | `WRONG: logit 0 at position 0 is 0x3d23cdf5 on 4 cores and 0x3d23cdf6 on 1 core` |
| A part leaves its last row out | the same | `WRONG: the tokens on 4 cores are not those on 1 core` |
| No FP for a worker (`CPACR_EL1` 0) | the same | `FATAL: core 1 (0x1) faulted at EL1, slot 4: esr=0x1fe00000 (fp-simd-access-trap)` |
| `HCR_EL2` 0 for a worker | `el2-4` | `faulted at EL2, slot 4: esr=0x3a000000 (illegal-execution-state)` |
| No time limit for a start | `lost` | no "NOT STARTED" until the boot's own limit |
| The vectors do not store "faulted" | `fault` | found by the second look after 2100 ms; "2 of 3 other cores stopped" |
| A stop does not reach the workers | `hot` | `FATAL: core 1 (0x1) did not stop within 2101 ms` |
| Refused work is handed out | `warm` | no "the rest of this answer on 1 core" |
| No limit for a product | `slow` | no "overran" |
| Cores without being asked | `one` | an `[smp]` line |
| Always `smc` | `el1-2` | the first core's `[exc] FATAL … (unknown-instruction)` |
| A fatal error leaves the others running | `fault`, `first` | no "3 of 3 other cores stopped" |
| The stacks are not looked at | `stack` | no fatal line |
| A core of another kind computes | `rounding` | 4 cores compute, not 3 |
| An abandoned core may come online | `late` | not "2 cores retired" |

Granite 4.0 350M, `scripts/test-llm-cores.sh real`, the recorded question, one boot at a time, the real threshold of 2^20 (1296 products shared in an answer). These are figures of an emulator and say nothing about the board:

| Cores asked | Host threads | Answer on 1 core, tokens/s | Answer on all cores, tokens/s | Prompt on all cores, tokens/s | Longest time between two checks on all cores | SHA-256 of the logits |
|---|---|---|---|---|---|---|
| 1 | one | 0.43 | - | - | - (646 ms on 1 core) | none printed |
| 2 | one | 0.42 | 0.46 | 0.66 | 616 ms | `a676da5e…5a2e`, both answers |
| 4 | one | 0.42 | 0.44 | 0.66 | 646 ms | the same |
| 8 | one | 0.44 | 0.42 | 0.64 | 651 ms | the same |
| 2 | one for each core | 0.44 | 0.77 | 1.22 | 341 ms | the same |
| 4 | one for each core | 0.44 | 1.25 | 2.11 | 184 ms | the same |
| 8 | one for each core | 0.43 | 1.22 | 2.33 | 157 ms | the same |

The four boots on one host thread took 9 min 56 s together; the one with 8 cores ran 153 s of its own time. A worker used 1 KiB of its 64 KiB of stack. With one host thread the cores take turns, so no gain can show; with a host thread for each core the gain shows up to 4 cores on this PC, which ran other work at the time.

The first boot with 8 cores and a host thread for each failed its check, and rightly: the heartbeat was printed inside the line of the sum (`[llm]  [tick] heartbeat 99 …` and the sum on the next line), because the sum was worked out, giving way to the heartbeat, after the line's start was written. The sum is now worked out first. The three boots with a host thread for each core were then run again, on a PC under load (load 17 of 20), and passed with the same sum; their speeds (0.29, 0.41 and 0.49 tokens/s, and 0.15 to 0.22 on 1 core) show the load, not the cores. In that run the longest time between two checks on 1 core was 2201 ms, above the 2000 ms a product may take on a worker: on an emulator under load that limit can be reached by a healthy core. No boot ended that way.

Deviations of the tests from the plan: the three `/psci` boots (decision 14 above), `smp-alloc` (13), and "300 ms for each row" (12).

**After two reviews** (2026-12-31). Two reviewers read the code and ran it; each finding was run again before anything was changed. What changed, and what was decided:

1. **A core that fails while it has no job is named.** Before, a fault or a panic was looked for only inside a product. With one worker, its failure made "how many cores" 1, so no product was handed out again, and at the end it was counted as "1 core retired": seen in QEMU with a worker that reads an unmapped address 2 ms after its third product, and nothing said. Now the hand-over refuses every job while a core is failed (`Lent::Failed`, before any other reason), a failed core still counts in `cores()` so that the caller gets there, the kernel's lender looks before every large product, also when the answer is on one core by then, and `retire` reports a failed core instead of counting it. Boots `idle-fault` and `end-fault`; with the old logic and the new flags both fail.
2. **On how many cores an answer was worked out is counted where the rows are written.** The answer's line and the panel's said the number of cores that were started. A build that never used more than two of eight cores, and one that fell back to one core after the first product, passed every boot that said "on 8 cores". Now each core's rows of the shared products are summed (`[smp]  Rows of shared products by core`), the products that are large enough are counted beside those that were shared, and "on N cores" is the number of cores that wrote a row. The script wants all large products shared (148 for the tiny model with `smp-all`, 1296 for Granite 350M), and as many cores with rows as the line says. `Helpers::cores` is asked once for each large product and for nothing else: that is now its contract, because the kernel counts there.
3. **`cores 1` in the stage file prints the sum of the one-core answer**, and changes nothing else. So the four boots of task 7.2 of `orin-llm-speed-v1` give four sums of their own. Without the line a one-core boot prints what it always did.
4. **The heap refuses a worker, in every image with more cores**, not in test images only as planned: `kernel/src/mem/global.rs` has a question that the machine sets before it starts the first core (`forbid_where`), asked before every allocation and release; a worker panics there, before the heap is read, and the first core reports the panic with the core's number. It costs one load of a pointer when no core was ever started, and a look at `MPIDR_EL1` afterwards, until the cores are retired. Boot `alloc` (`smp-alloc@2`). This replaces decision 13 of "As built".
5. **Stacks: a wider band, and no unmapped page.** A reviewer asked for an unmapped page below each stack. Not done: the kernel runs on UEFI's page tables and never changes an entry that exists (`one_page.rs`); an unmapped page would mean splitting UEFI's blocks and changing live entries, with every core's TLB to be told, for stacks of which 1 KiB is used. Instead the band that must stay unused is 16 KiB of the 64, not 4, the script wants at most 8 KiB used, and the limit is in the table of what QEMU cannot say. A frame that jumps more than 16 KiB at once would still not be seen; nothing a worker runs has one.
6. **A fault at EL2 is looked for in memory, wherever core 0 decides about a core.** By reading: on the board a worker at EL2 writes its state with the caches off, so core 0 could go on reading "online" from its cache, find the core only as "did not stop" 2.1 s later, and count one stopped core too few. Now the fault record is read again from memory once a millisecond while core 0 waits for a product, before a start is given up, in the count of stopped cores, and before and after the cores are sent away. The worker's EL2 vectors and its record are set as its first two instructions at EL2, not after nine other register writes, so an early exception is its own to report. None of this can be seen in QEMU, which has no caches.
7. **`PSCI_VERSION` is read from `w0`.** It is a 32-bit call; "not supported" is -1 in `w0` and need not be sign-extended. The old code read that as version 32767.65535 and went on to `CPU_ON`. `CPU_ON` is a 64-bit call and was right.
8. **The hand-over is under Miri in CI** (weekly), and its tests free what they make: they leaked the pool, which Miri reports at exit (6 leaks before, none after; 23 tests pass, 4 that wait for real time are left out).
9. **One boot with cores that really run at once is in CI**: `el2-4` with a host thread for each core, alone, after the suite. On one host thread no two cores ever run at the same time.
10. **The panel's line is tested**: `scripts/test-boot-screen.sh` boots two cores with a screen and compares the panel, pixel by pixel, with a picture that says "on 2 cores (1 core: …)".
11. **Not changed: "all logits".** A reviewer noted that 8 positions are compared. The recorded answers have 8 tokens, the last of them the end mark: the prompt's position and 7 steps are 8 positions, so every logit of the answer is compared.
12. **Not changed: the wording about the recorded reference.** A reviewer found "equals the recorded reference" in the implementer's report too strong. "As built" says it as it is: the host test compares the tiny model's logits on 1, 2, 4 and 8 cores bit for bit with those of the one-core session, and with the recorded reference the tokens exactly and the logits within the fixture's tolerance.

QEMU after the review, on the image of the last code commit:

| Suite | Result |
|---|---|
| `scripts/test-llm-cores.sh tiny`, one host thread for a machine, three boots at a time | 31 boots pass (the 26, and `asked-one`, `lost-all`, `idle-fault`, `end-fault`, `alloc`), 130 s. One sum of logits, `58b1fb86…f00a`, 15 times in the eight boots that are compared, on 1, 2, 3, 4 and 8 cores; 148 of 148 products shared; with 8 cores each wrote 704 rows |
| The same with a host thread for each core, one boot at a time | `el2-2`, `el2-4`, `el2-8`, `el1-2`, `el1-8`, `more`, `fewer`, `lost`, `fault`, `idle-fault`, `end-fault`, `alloc`: 12 pass, the same sum |
| `scripts/test-llm-cores.sh real`, Granite 4.0 350M, cores 1, 2, 4 and 8 | 4 pass; seven sums, all `a676da5e…5a2e`; 1296 of 1296 products shared; rows by core 1 426 432 each with 2 cores, 713 216 with 4, 356 608 with 8; 1 KiB of stack |
| `scripts/test-boot-screen.sh` with the two-core boot | 20 boots pass; the panel shows "1.30 tokens/s, on 2 cores (1 core: 1.30)" (with `llm-slow`, which hides any gain) |

Each new check was also seen to fail, in a copy with one thing as it was or broken:

| Copy | Boot | What the log said |
|---|---|---|
| The image before the review | the whole suite | 18 failures: no sum in `asked-one`, no count of products or rows in the eleven boots that compare, no "No further core computes", no fatal line for the three new faults, and the stack line's old wording |
| The new test flags, the old logic for a failed core | `idle-fault`, 3 of 3 runs, and once with a host thread for each core | no FATAL; `Answer: … on 2 cores`, `[smp]  1 core retired` |
| The same | `end-fault` | no FATAL; `[smp]  1 core retired`, `Most stack used by a worker: 0 KiB` |
| The heap asks nobody | `alloc` | no FATAL: the worker's allocation went through |
| After the first shared product, silently alone | `el2-2`, `el2-8`, `fewer` | `Products shared with other cores: 1 of 148 that are large enough`; the script: `('products shared', ('1', '148'), 148)` |
| Never more than two cores | `el2-8`, `fewer` | `Answer: … on 2 cores`, `Rows of shared products by core: 0: 2816, 1: 2816, 2: 0, … 7: 0`, `8 cores were to compute, and 2 cores did` |

No boot of these runs showed only the firmware's banner; none was repeated. The first run of the boot-screen suite started up to six QEMU at once, above the limit of four on this PC, before the runs were put behind the limiter; it passed, and was run again within the limit.

**Alternatives not taken**

- *Cores started before core 0 leaves EL2.* The EL1 regime does not exist yet at that point, and in QEMU nothing would be gained: it starts cores at EL2 anyway.
- *A queue of small pieces that cores take as they come.* Still equal bits, and it evens out core 0's tick. But which core computed which row would differ from run to run. Kept for task 5.4 if equal parts leave core 0 behind.
- *Interrupts on the workers to reach a stuck one.* A core that ignores its row boundary may ignore an interrupt as well, and each core would need its part of the interrupt controller. The time limit and the fatal rule cover it.
- *One buffer for each worker, copied back, as on the host.* Needs the heap, or a second copy of every result.
- *The answer on all cores only, without the one-core answer first.* Then nothing in the boot says what the bits should be.

## Risks / Trade-offs

- **UEFI cannot read large files from USB well** → measured first, on the board, with a build that only reads and checks.
- **The heap's allocator meets this load for the first time** → the tiny and the full model run in QEMU; allocation failure ends generation with a message, not in a panic, where the code allows it.
- **Slow cores under UEFI's clock settings** → measured on the board. Raising the clock is a separate change with its own safety review, because it raises power and heat.
- **Several cores heat the chip more** → cores are added one at a time in an attended run; the limits of `orin-thermal-fan-v1` apply.
- **A core that hangs** → the first core stops waiting after a limit and ends generation. It cannot stop the other core, so the run ends as a fatal error with the fan at full speed.
- **The date** → every step ends with something that can be shown. If time runs out after group 4, the demonstration exists, only slower.
- **A demonstration invites leaving it running** → the rule stays: attended only, until a hardware watchdog covers boot and run time.

## Migration Plan

New feature, off in the normal image until it has passed on the board. Without it, the kernel neither looks for a model nor contains the runtime. To undo: build without it.

## After this change

- **gpt-oss-20b on the CPU** as its own change: 4-bit weights, mixture of experts, its tokenizer. 13.76 GB must be split on FAT32.
- **GPU:** `orin-ga10b-compute-v1`, our own driver written in Rust. EwokOS (Apache-2.0) shows publicly that it can be done; it informs the order of steps and register behaviour, and no source is copied. That change first needs the owner's decision on NVIDIA's signed firmware.
