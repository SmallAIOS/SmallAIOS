# Design

## Context

Motivation and split of work: `proposal.md`. Read in the source at `b6b6f97`, or tried in QEMU 8.2.2 with OpenSBI 1.3 on 2027-01-01 where marked "tried":

| State today | Where |
|---|---|
| Hart 0 starts, prints, parses the device tree, halts. Any other boot hart parks for ever | `arch/riscv64/src/boot.rs:38`, `lib.rs:39-115` |
| Page faults, illegal instructions and unknown exceptions have empty handlers and repeat for ever without a word | `trap.rs:223-236` |
| The timer handler counts nothing; nobody switches interrupts on | `trap.rs:198` |
| The trap frame saves the integer registers and four CSRs, nothing of the floating-point or vector unit | `trap.rs:18-160` |
| Nothing sets `sstatus.FS` or `VS`. Tried: OpenSBI leaves FS on; VS is on with `v=true` but off with only `zve32f` | `arch/riscv64/src` |
| The heap is never started | `lib.rs` |
| `parse_dtb` takes all memory as usable; `exclude_range` exists and is used only by tests. Firmware, device tree and model lie inside that memory | `kernel/src/mem/phys.rs` |
| The UART has a fixed address, one-byte register spacing and a fixed divisor | `uart.rs:13-62` |
| `.text.entry` is kept first by the linker script, but `_start` is in `.text.boot`; it is first by luck | `linker.ld`, `boot.rs:30` |
| The Granite decoder compiles for `riscv64gc-unknown-none-elf` unchanged (tried: compiled, not run) | `onnx-rt`, features `cpu,decoder` |
| The one hot loop is `dot_bf16`, with a NEON form and a portable one | `onnx-rt/src/model_loader/dot.rs` |

Granite, tiny or real, has never been seen to run on RISC-V.

## Goals / Non-Goals

**Goals:**
- One kernel image that runs in QEMU now and on the later chip design, told apart only by the device tree.
- The recorded tokens, in every form: scalar, with vectors, with 8-bit weights.
- Vector code that does not know the vector length and stays inside what a small integer-only unit offers, where that is the target.

**Non-Goals:**
- Page tables. The kernel runs in S-mode with translation off, in QEMU and at first on the chip. `paging.rs` has only Sv48; the core planned for the chip has Sv39 (its device tree says `riscv,sv39`).
- More than one hart. One boots, the others stay parked.
- Saving vector registers for several tasks. One task uses them.

## Decisions

### D1: Visible faults first

Every exception that is not handled prints `scause`, `sepc`, `stval` and stops, as AArch64 does with `[exc] FATAL`. This is the first task because every later mistake shows up here. A test build faults on purpose so that CI sees the message.

### D2: The kernel switches the units on, and saves what the handler may touch

`sstatus.FS` is set at start. `VS` is set only when the build has vector kernels and the device tree names a vector extension. The kernel then asks for the greatest length with `vsetvli` (8-bit elements, one register), which is the register length in bytes, and prints it. It does not read `vlenb` and does not demand that `VS` reads back as set: the small unit planned for the chip has neither (`kr260-riscv-vector-v1` D5).

Which vector kernels run is chosen once at start, from the device tree:

| Device tree names | Level | Matrix product with 8-bit weights | Everything else |
|---|---|---|---|
| `v` | full | RVV | the contract's RVV kernels, floating point included |
| `zve32x`, `zve32f`, or the chip's own string | integer | RVV, listed instructions only | scalar |
| none of them | none | scalar | scalar |

The contract selects kernels when the image is built (its D5, feature `simd-rvv`). That stays: the feature decides which kernels are **in** the image. This change adds which of them **run**, because one image must serve QEMU and a chip on which a floating-point vector instruction traps. `zve32f` counts as integer on purpose: so QEMU takes the chip's path. The addition is offered to the contract with task 5.1. The level is printed, so a slow scalar run is not taken for a vector run.

The target `riscv64gc` lets the compiler use floating-point registers anywhere, the trap handler included. So the trap frame also saves `f0` to `f31` and `fcsr`. It does not save vector registers. Instead vector instructions exist only inside the named assembly kernels (D6), and a check of the disassembly proves that no other function has one.

*Alternative:* save the vector registers too. At a vector length of 1024 bits that is 4 KiB per interrupt (calculated), and the later small unit may have no vector store. Rejected until two tasks need vectors.

### D3: Memory

Usable memory is the `/memory` node minus the firmware below the kernel, `/reserved-memory`, the kernel image and stacks, the device tree, and the model block. What is cut out uses `exclude_range`. The heap takes the largest region left, at most 1 GiB, which is what the page allocator can describe. Granite 350M used at most 70 MiB of heap on the Orin (`docs/benchmarks/granite-orin-bare-metal.md`), with the weights outside it. A range that does not fit or overlaps stops the model, not the boot.

The model runs on its own 1 MiB stack with a guard pattern, as on AArch64.

### D4: Time

The clock is `rdtime`, its rate is `timebase-frequency` from the device tree (10 MHz in QEMU). The tick uses the SBI timer call, 100 times a second; the CLINT registers belong to the firmware. 100 and not 1000, because on a slow chip each tick passes through the firmware twice and nothing here needs a finer one.

The heartbeat must not depend on operators ending: on a slow core the output matrix alone is 102.8 million products (100,352 × 1,024, calculated). So the decoder also calls the work gate inside long products, at least every 2 seconds on the slowest planned machine. The piece size is a number of products, not a time.

### D5: The model block

The model directory with its `SHA256SUMS`, as `scripts/make-model-dir.py` makes it, packed as an uncompressed `ustar` tar. The address and size come from `/chosen` `linux,initrd-start` and `-end`. QEMU writes these itself with `-initrd` (tried with a file of 704,786,224 bytes: address and size were right; the contents were not read back). A board loader writes the same two values.

The reader lives in `kernel` beside `model_files.rs`, is tested on the PC, accepts regular files with plain names only and checks every length against the block. Then the existing checksum rules apply: nothing is parsed before its checksum is right. The list finds damage, not tampering, as on the Orin.

*Alternatives:* `cpio` has 8 hexadecimal digits for a size, so 4 GiB at most, too small for later models; an own format needs an own tool; virtio-blk does not exist on the board.

### D6: Vectors by assembly, switched on per function

The pinned nightly has the target features but no RVV intrinsics in `core::arch`. Inline assembly with `.option arch, +v` around it compiles for plain `riscv64gc` (tried). So the build never gets `+v` as a whole, and the compiler cannot put vector instructions into the trap handler. The switch is the contract's feature `simd-rvv`.

Every kernel asks for its length with `vsetvli` and never assumes one. Two profiles are tested:

| Profile | QEMU | For |
|---|---|---|
| V | `v=true`, `vlen` 128, 256 and 1024 | `f32`, BF16 and integer kernels |
| small | `v=false,zve32f=true`, `vlen` 64 and 128 | integer kernels only |

QEMU 8.2.2 has no `zve32x` switch (tried). `zve32f` is the nearest, and it would let a floating-point vector instruction pass. Two checks close that gap. The disassembly check fails if an integer kernel contains a vector instruction outside a written list. It cannot tell which kernels are reached, and the image does hold floating-point ones. So in the small profile QEMU also writes down the code it runs (`-d in_asm`; tried with a small program, it lists the vector instructions), and the check fails if any vector instruction there is outside the list. That list is the instruction set the chip's unit must have, and `kr260-riscv-vector-v1` takes it from here.

An integer dot product written this way gave the scalar result in S-mode at 128 to 1024 bits with `v=true` and 32 to 128 with `zve32f` (tried, 100 elements). That shows correct results in an emulator and no more.

### D7: 8-bit weights need 8-bit activations on a small unit

The contract's 8-bit product multiplies 8-bit weights with `f32` activations and must match within `1e-4 + 1e-4·|ref|` (its D2, D7). A unit without floating point cannot do that. This change adds a second form:

- per row `x` of activations: `sx = max|x| / 127`, `qx = round_half_even(x / sx)`, both on the scalar unit;
- per row `r` of weights: `sum = Σ qw[r,i] · qx[i]` in 32-bit integers;
- `y[r] = s · sx · scale[r] · sum`.

The weights and their scales are the contract's Q8, unchanged; no second file format. The sum is exact: with 2,048 inputs it is at most 2,048 × 127 × 127 = 33 million, far inside 32 bits (calculated). So every implementation, scalar, RVV or hardware, must give the **same integer**, which is a much sharper test than a tolerance. A row of zeros gives zero; a value that is not finite is refused.

Rounding the activations adds an error the contract's tolerance does not allow. Whether the model still answers correctly is **not known**. It is tried first, in Python with the reference implementation, before any Rust is written. If the recorded answer changes, the result goes to the owner with the choices: 16-bit activations, finer groups of scales, or a unit with `f32`, which costs more logic.

RVV 1.0 can do this with widening multiply-adds to 16 bits, at most two sums before they overflow, then widening to 32. The draft 8-bit dot-product instruction (Zvdot4a8i, formerly Zvqdotq) would do it in one step. It was not ratified in late 2026 (https://fprox.substack.com/p/risc-v-matrix-extensions) and QEMU 8.2.2 does not have it. This change uses RVV 1.0 only.

### D8: Shared answer code

Heap estimate, prompt handling, generation, speed report and the `[llm]` lines move from `arch/aarch64/src/llm.rs` to `onnx-rt::llm`. What differs is passed in: clock, text output, monitor, and the files. The module depends on nothing in an arch crate. The lines keep their exact form, so the comparison in `scripts/test-llm.sh` serves both. The heat and screen parts stay in AArch64.

The move is its own commit, checked with the AArch64 QEMU tests before anything on RISC-V uses it. The speed lines are printed in QEMU too, since it is the same code, but no document quotes them.

### D9: What the chip will need is read from the device tree now

UART: base, `reg-shift`, `reg-io-width`, `clock-frequency`, `current-speed`. The public CVA6 port to the KR260 has its UART at QEMU's address but with registers four bytes apart and 32-bit access only (https://github.com/planvtech/cva6/blob/kr260/corev_apu/fpga/src/bootrom/cv64a6_kr260.dts.in). The first lines of a boot use QEMU's defaults only if the device tree cannot be read. Host tests parse both trees, so the chip's case is covered before the chip exists. Our test tree is written by us.

## Risks / Trade-offs

- **[8-bit activations spoil a small model's answers]** → tried in Python first; nothing else in the change depends on it.
- **[The contract is late]** → groups 1 to 4 stand alone and are the release goal. Vector code is not written here as a stopgap, because it would be written twice.
- **[The real model takes too long in QEMU]** → only the tiny model is in CI; the real one is run by hand without a time claim.
- **[Moving the answer code breaks the Orin]** → own commit, same lines, AArch64 tests unchanged; the next Orin session confirms it on the board.
- **[QEMU forgives what a chip does not]** (misaligned access, missing fences, vector instructions outside the small profile) → the checks of D6 on the image and on the code that ran, and simulation of the real design in the next change.
- **[OpenSBI picks another hart]** → tried with `-smp 4`: it chose hart 2, 3, 0, 3, 0, 0 in six starts. The first hart that arrives boots.

## Open Questions

- The time limit the tiny model needs in CI on RISC-V; measured in task 3.4.
