# Design

## Context

Motivation, gates and owner decisions: `proposal.md`. Sources S1 to S24: `sources.md`. Everything below that depends on O1 to O6 is written for the recommended answer.

What makes this feasible: a public port of CVA6 to this very board already uses QEMU's addresses for memory, serial port, timer and interrupt controller (S7, S9). What makes it uncertain: that port is a draft by others, we have not run it, it has no vector unit, and no size is published.

## Goals / Non-Goals

**Goals:**
- One kernel image for QEMU, simulation and board. The device tree holds every difference.
- A vector unit that is small, tested exactly, and reads the same program code QEMU ran.
- Each fault found at the cheapest place: QEMU, then simulation, then board.

**Non-Goals:**
- A general RVV processor. Unlisted instructions trap.
- Speed records. First the answer, then measured time, then a higher clock.
- SmallAIOS on the ARM cores, or sharing memory with Linux.

## Decisions

### D1: CVA6 as scalar core (needs O1)

| Candidate | For | Against |
|---|---|---|
| **CVA6** | SystemVerilog; S-mode, Sv39, floating point; runs on this board at 66.7 MHz according to its port; has an attachment for a vector unit (S18) | about 47,000 LUTs (S15), 40 % of the chip |
| Rocket | well tested; vector interface | Chisel, so Java and Scala in the build; no Kria port found |
| VexiiRiscv, legend64, Muntjac | smaller | Scala build, or very new, or no port; no figure for this chip |
| Own core | fully ours | a project of its own before the first kernel text |

CVA6 with Ara needs more LUTs than the chip has (S15). Saturn's smallest published integer build, with its core, is 82,858 LUTs (S16), above our ceiling before anything else is added. So the vector unit is our own.

CVA6 and its port are fetched at a pinned commit into the build directory, never copied into this repository. Our changes to it are kept as small patches or as configuration. Every licence in the files actually used is listed first.

### D2: Address map

| What | Address | As QEMU `virt`? |
|---|---|---|
| Timer (CLINT) | 0x0200_0000 | yes |
| Interrupt controller (PLIC) | 0x0C00_0000 | yes |
| Serial port | 0x1000_0000 | address yes, register spacing no: 4 bytes, 32-bit access (S9) |
| Memory | 0x8000_0000, 2 GiB | yes, with `-m 2G` |
| Firmware, kernel | 0x8000_0000, 0x8020_0000 | yes |
| Device tree | placed by the loader, address in `a1` | same rule |
| Model block | address in `/chosen` | same rule |

The serial difference is handled by the kernel's driver (`riscv-granite-vector-v1` D9), not by another UART in the fabric. The time counter runs at half the clock (S9), so the device tree carries the rate of each build.

The port marks only the first 1 GiB as cacheable and executable (S10). Our configuration marks all 2 GiB as cacheable. Otherwise a model that reaches beyond 1 GiB would be read uncached by the scalar core.

### D3: Who owns which memory

The board has 4 GiB: a lower 2 GiB at ARM address 0 and an upper 2 GiB at 0x8_0000_0000. The RISC-V side gets the whole upper half; the fabric adds 0x7_8000_0000 to every address. The ARM side keeps the lower half.

The hand-over has one direction and one moment:

1. The RISC-V core is in reset. The loader writes firmware, kernel, device tree and model through JTAG, reads checksums back, and refuses anything that would reach past the window. A review of the public port found that such an image can wrap around into the ARM program (S11).
2. The ARM program runs from on-chip memory, maps the upper half not at all, and writes back and drops its caches.
3. Reset is released. From then on no ARM code and no debugger reads or writes the upper half. To look at it, the core is put back into reset first.

In the fabric, both memory ports compare each address with the window and answer everything else with an error, which the kernel prints as a fault. So a wild RISC-V access cannot reach the ARM side either. The chip also has protection units that could forbid the ARM side the upper half; whether they can be used here is looked up in AMD UG1085 as part of task 3.2. Until then it is a rule, not a barrier.

*Alternative:* load from the board's stock Linux. It would have to give up 2 GiB, and nobody here knows yet how without changing its SD card. Later, if ever.

### D4: Caches and order

The ports HP0 to HP3 do not look into the ARM caches, which is right, since the ARM side never touches that memory. Inside the fabric:

- The scalar data cache writes through (S10), so memory is up to date once its write buffer is empty.
- The first vector unit **loads only**. It has no store instruction. Results go back through a scalar register. So no cached copy can become stale, and a whole class of faults does not exist.
- Rule for the kernel: a `fence` after writing activations and before the first vector load of them. The unit waits until the scalar side has no store on its way. A test in simulation does this millions of times with random delays.
- Weights never change after the start.

A store instruction is added only if measurements show the need, together with invalidation of the scalar cache, for which CVA6's dispatcher has ports (S18).

### D5: The vector unit

- **Attachment:** CVA6's vector dispatcher (S18) first. CV-X-IF is the fallback. A spike in simulation decides, with a unit that can only set the length and add.
- **Instructions:** exactly the list `riscv-granite-vector-v1` task 6.3 produces: length setting, 8-bit loads, widening multiply and add, reduction, moves. 32-bit elements at most, no floating point, no stores. Anything else traps as an illegal instruction. This is a **subset** of Zve32x and the device tree must not claim Zve32x; it names an own string, and on that the kernel enables the integer kernels and no others.
- **Width:** 128 bits per cycle, equal to one 128-bit memory port.
- **Register length:** to be fixed in simulation between 256 and 1024 bits. Reason for 1024: a group of eight registers then holds 1,024 bytes, one whole row of activations of Granite 350M (S24), so activations are loaded once and only weights stream. At 256 bits each row of weights would need the activations loaded again in pieces, or the product cut into column blocks. Long registers cost little in the published small unit (S17).
- **Memory:** own 128-bit read port at HP1, long bursts in address order. HP0 stays with the core. HP1 and HP2 are not used together (S5).
- **Addresses:** physical. The kernel runs without translation. If translation is on, the unit refuses to load. The whole range is checked before the first byte, so a fault is precise.
- **Interrupts:** a running instruction ends first; the longest one is bounded and its time recorded. Handlers contain no vector instruction (`riscv-granite-vector-v1` D2).
- **Dot product (O6):** an own opcode in the space RISC-V reserves for such use, off by default, with its own kernel variant chosen at build time. Replaced by the official instruction once ratified.

*Why not an accelerator with registers in memory?* `fpga-custom-npu-v1` does that. Here the point is to prove vector instructions on a processor SmallAIOS runs on.

### D6: Budget

Ceiling 70 %, so that 30 % stay free for debugging and timing:

| | K26 (S1) | Ceiling (calculated) | CVA6 (S15, other chip) | UART, timer, interrupts, buses | Vector unit | Sum |
|---|---|---|---|---|---|---|
| LUTs | 117,120 | 81,984 | 47,000 | 6,000 | 15,000 to 20,000 | 68,000 to 73,000 |
| Block RAM | 144 | 100 | 60 | few | 10 to 20 | 70 to 80 |
| UltraRAM | 64 | 44 | 0 | 0 | 0 | 0 |
| DSP | 1,248 | 873 | 27 | 0 | about 20 to 100 | below 130 |

Only the CVA6 column is published. The rest is estimated, not measured. Order of saving if it does not fit: smaller caches, no second debug aid, 64-bit vector datapath. Raising the ceiling is an owner decision.

### D7: Clock and reset

Timing is closed for 66.667 MHz. The first runs of every new bitstream use 33.333 MHz, which gives the same serial speed of 115,200 with an error below 0.5 % (calculated, divisor 18 and 36). Then 66.667. Anything higher is a task of its own after G7. A build that misses timing is an error, not a warning, and is never loaded.

One reset for core, unit and buses, held by the ARM side. It is released only after memory and clock are up, and can be set at any time. Setting it must leave no half-finished memory transfer behind: transfers are drained or cut off at the border, shown in simulation.

### D8: Loading

JTAG over the board's own USB cable, as in the public port (S11): ARM side into JTAG start mode by script, reset, bitstream, PMU firmware (O3), clocks and memory, ARM program, images, release. All of it is volatile. Loading the real model is 353 MB in 8 bits (calculated) and its time over JTAG is unknown; the first memory session measures it with 64 MB. If it is beyond an attended session, the fallback is that the ARM program reads the model from a USB stick or a card the owner inserts, read only. That is a change of this design and goes to the owner.

Scripts are our own. A check refuses scripts that contain a command for flash, eFuses or key memory.

### D9: The ARM program

Small, bare-metal Rust for one ARM core, running from on-chip memory. It passes characters between the fabric's serial port and the board's USB serial port, reads the chip's own temperature sensor, prints it once a second on lines of its own, and holds the RISC-V side in reset at the stop limit or when told to. It is the watcher, so it must not depend on the kernel under test. A hang of this program shows as a missing line, and the person present cuts the power.

### D10: Heat and fan

The chip's limit is 85 °C (S3). Warning at 70, stop at 80 °C; both are our choice. The fan is driven through the fabric (S13) and the public port does not drive it (S12). So our design drives the pin for full speed, always. Level and pin are read from the board's documents and compared with a look at the fan in the first session. The fan must be seen turning with the design loaded before any longer run.

Power is read at a meter between socket and supply. The supply chips' management bus is not touched, because a wrong write there can harm the module.

### D11: Simulation

Verilator runs the RTL with the same firmware, kernel image, device tree form and tiny model as the board. Spike checks the scalar core's instructions, and the Rust scalar form of the integer product checks the unit, sum for sum. Random tests cover lengths, alignments, delays and interrupts.

A whole Granite answer is far too long for RTL simulation (our judgement, not measured). The path is: QEMU proves the program, simulation proves the hardware on the tiny model and on single rows of the real one, the board proves both together.

### D12: What speed to expect

One token needs every weight once: 352 MB in 8 bits, 352 million products (S24, calculated).

| Design | Limit | With half of the time lost in the unit and 10 to 20 million scalar cycles |
|---|---|---|
| 128 bit, dot product, 66.7 MHz | 3.0 tokens/s | 1.0 to 1.2 |
| same, RVV 1.0 instructions only | 0.8 | 0.3 to 0.4 |
| 64 bit, dot product, 66.7 MHz | 1.5 | 0.6 to 0.7 |
| 128 bit, dot product, 100 MHz | 4.5 | 1.6 to 1.9 |

All calculated from assumptions that are not measured. At one token a second the 37 prompt tokens take about 40 seconds. The memory itself is not the limit: 19.2 GB/s would allow 54 tokens/s. The port width times the clock is.

Without the vector unit the real model would take about 53 s per token if one product costs 10 cycles (calculated from an assumed cost). So it is not a gate. For comparison, a fixed accelerator on the same module reaches 4.9 tokens/s with a model of 7B at 4 bits (S19). It shows what the chip can do, not what a processor of this size will.

Later steps, outside this change: 100 MHz; 4-bit weights with a 256-bit datapath behind the same port; a second port.

## Risks / Trade-offs

- **[Core and unit miss the budget or 66.7 MHz]** → G0 gives the real size of the core first; the unit is built at 64 and 128 bits; a lower clock is accepted for the proof.
- **[The public port is withdrawn or changes]** → pinned commit with checksum, with a copy kept outside this repository; the port's facts needed here are in `sources.md`.
- **[Vivado version]** → the port was tested with 2022.2 only (S8). Try 2025.2, fall back to 2022.2; the version is pinned in the provenance. WSL is not on AMD's list (S22), so a native system may be needed.
- **[Scalar work eats the gain]** → cycle counters per operator from G5 on, before the unit is finished.
- **[Order between core and unit]** → load-only unit, fence rule, random tests (D4).
- **[Fault only on hardware]** → keep 30 % free for an on-chip logic analyser; its use needs no other design.
- **[Damage to the board]** → nothing permanent, no supply bus, fan full, temperature stop, attended only.

## Open Questions

- Register length between 256 and 1024 bits: settled by simulation in task 7.3; kernel code works for all.
