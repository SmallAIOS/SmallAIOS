# Proposal

> Planned 2027-01-01 for v0.6.0. Planning only; no design, code or bitstream exists yet, and nothing has been tried on a board. Follows `riscv-granite-vector-v1`, which makes the same kernel answer in QEMU. Facts and their sources: `sources.md`.

## Why

SmallAIOS is to run on many processors, in time on ones built for it. The KR260, of which one is available for tests, has a programmable chip large enough for a small 64-bit RISC-V core with a small vector unit. If SmallAIOS boots there and Granite 350M answers, two things are proven on hardware at once: the kernel runs on a RISC-V chip and not only in an emulator, and a vector unit of our own design works with our own kernels.

It will not be fast. With instructions of the RISC-V standard only, the estimate is about 0.3 tokens per second. With an own dot-product instruction (decision O6) it is 0.7 to 1.0, and 3 if nothing were ever lost. All of this is calculated from assumptions, not measured (`design.md` D12). The value is the proof and the measured numbers, not the speed.

## What Changes

- **A RISC-V system in the KR260's fabric** that runs SmallAIOS itself: one 64-bit core, serial port, timer, interrupt controller, and a window of 2 GiB of the board's memory. Its addresses equal those of QEMU's `virt` machine, so one kernel image serves both; the device tree tells it what the processor can do.
- **An integer vector unit** beside the core, for 8-bit weights. It offers a written subset of RVV 1.0, and fetches weights through its own memory port. It is attached through CVA6's coprocessor interface, which needs three small changes to CVA6 (`design.md` D5).
- **The ARM cores only load and watch.** They bring up memory and clock, put the design, firmware, kernel and model in place, pass the serial text on, read the temperature, and stay out of the memory they gave away. SmallAIOS does not run on them here.
- **Stages with a gate each.** No stage starts before the gate of the one before is passed and recorded:

| Gate | Where | Proof |
|---|---|---|
| G0 | PC | the scalar design builds; real size and timing recorded; within budget |
| G1 | PC | the same kernel image boots in a simulation of the design and the tiny model answers |
| G2 | board | serial text from the kernel |
| G3 | board | 10 minutes of tick and heartbeat |
| G4 | board | memory test of the whole window, and its speed |
| G5 | board | tiny model, scalar |
| G6 | PC, then board | vector unit passes in simulation, then the tiny model with vectors |
| G7 | board | Granite 350M with 8-bit weights answers the recorded question, with RVV 1.0 instructions; if O6 is yes, a second time with the dot product |

- **Nothing permanent on the board.** No eFuses, no keys, no boot flash, no SD card. The card with the board's own system is out of the board whenever a design is loaded. Power off, and the board is as before. Every run is attended.

## Owner decisions

**Answered on 2027-01-01: the owner agreed to all six as recommended.** This allows no building, download or board session yet; those start with the tasks. Reasons are in `design.md`.

| # | Question | Decided, as recommended | Needed before |
|---|---|---|---|
| O1 | May the scalar core be an existing open-source design? | Yes for the scalar core; the vector unit is our own. CVA6, licence Solderpad 0.51, which may be treated as Apache-2.0; parts of it carry their own licences, to be listed and checked first. It stays a pinned download outside this repository | G0 |
| O2 | May AMD's Vivado be used, as a build tool only? It is proprietary; no open tool for this chip was found | Yes, the free edition at a pinned version; nothing of it in the repository or the kernel | G0 |
| O3 | May AMD's ready-made PMU firmware (`pmufw.elf`) be loaded into the chip's memory at each start? The public CVA6 port does this | Yes, downloaded, compared with a pinned checksum, never committed | G2 |
| O4 | Which machine-mode firmware? The kernel needs SBI calls, which QEMU gets from OpenSBI, a C program | OpenSBI (BSD-2-Clause) at a pinned version first; an own one in Rust later | G1 |
| O5 | In which language is the vector unit written? | SystemVerilog, because simulator, Vivado and CVA6 all read it. Kernel, loader program and test models stay Rust | G6 |
| O6 | May the unit have an 8-bit dot-product instruction? Worth about four times in products per cycle, and about 0.7 to 1.0 tokens/s instead of 0.3 (calculated). The RISC-V one is a draft | Yes, off by default, in the opcode space reserved for own instructions until the official one is ratified. The path with ratified instructions always works and is in the same kernel image | G6 |

Had O1 been "no", this change would be a different and much larger one (an own 64-bit core that boots a kernel), and the plan must be written again.

## Relation to the other FPGA changes

`fpga-accelerator-hal-v1`, `fpga-dpu-backend-v1`, `fpga-manager-v1` and `fpga-custom-npu-v1` stay. They run SmallAIOS **on the ARM cores** and use the fabric as an accelerator. This change runs SmallAIOS **on a processor in the fabric**.

| Shared | Not shared |
|---|---|
| The board, and what is learned about it: memory ports, temperature, loading | The ARM board crate, its UART, interrupt controller and DMA framework of `fpga-accelerator-hal-v1`. This change does not wait for them |
| The rules of `fpga-custom-npu-v1`: sources under `hw/`, `VERSION` and provenance, no committed bitstream, simulation against the CPU reference, 70 % ceiling | Its choice of Vitis HLS, its ban on other hardware languages, its wait for DPU measurements |
| The exact integer product of `riscv-granite-vector-v1`, a candidate for that NPU too | The design itself. Both together exceed the ceiling; one design is loaded at a time |

## Capabilities

### New Capabilities
- `kr260-riscv-soc`: the system in the fabric: address map, memory hand-over, clock, reset, budget, provenance.
- `riscv-integer-vector-unit`: what the vector unit executes, how it reaches memory, what it does with everything else.
- `kr260-board-safety`: rules for every session with the board.
- `kr260-riscv-bringup`: the gates, loading, and the answer with its record.

### Modified Capabilities
<!-- none -->

## Impact

- **New tree `hw/riscv-vector/`,** outside the Cargo workspace: own RTL, constraints, build and load scripts, `VERSION`, pins with checksums. No third-party source, bitstream, firmware or model.
- **Code:** a small bare-metal Rust program for one ARM core; small corrections in `arch/riscv64` found on hardware; one more vector kernel in the same image if O6 is yes.
- **Depends on:** `riscv-granite-vector-v1` groups 1 to 4 for G1 to G5, and its task 5.2 and group 6 for G6 and G7, which in turn needs `llm-operator-contract-v1` group 6.
- **CI:** lint and simulation of our own RTL with open tools. Vivado does not run in CI.
- **Not in this change:** several harts, Linux on the fabric core, 4-bit weights, a second memory port for weights, network, SmallAIOS on the ARM cores, partial reconfiguration, any use in a product.

## Size

About 7 board sessions are planned, one for each purpose in `tasks.md`; with failures, 10 to 15 are more likely (estimated, not measured). Largest unknowns, in this order:

1. Whether a 350M model keeps its answer with 8-bit activations. If not, the unit needs floating point and may not fit. Known from `riscv-granite-vector-v1` task 6.1, before any RTL.
2. The real size and clock of core plus vector unit. No number for the KR260 is published.
3. Whether three small changes to CVA6 are enough to attach a vector unit through CV-X-IF with right faults, interrupts and memory order. The dispatcher CVA6 once had for this is gone.
4. How much time the scalar work takes at 66.7 MHz. Attention stays scalar and grows with the length of the text.

v0.6.0 is the target, not a promise: two other changes must be done first. G0 to G5 are a result worth a release by themselves.
