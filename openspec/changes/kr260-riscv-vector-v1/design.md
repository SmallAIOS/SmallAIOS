# Design

## Context

Motivation, gates and owner decisions: `proposal.md`. Sources S1 to S30: `sources.md`. The owner agreed to the recommended answers to O1 to O6 on 2027-01-01.

What makes this feasible: a public port of CVA6 to this very board already uses QEMU's addresses for memory, serial port, timer and interrupt controller (S7, S9). What makes it uncertain: that port is a draft by others, we have not run it, it has no vector unit, and no size is published.

## Goals / Non-Goals

**Goals:**
- One kernel image for QEMU, simulation and board. The device tree holds every difference, also which vector instructions may be used.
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
| **CVA6** | SystemVerilog; S-mode, Sv39, floating point; runs on this board at 66.7 MHz according to its port; has an interface for a coprocessor, CV-X-IF (S18) | about 47,000 LUTs (S15), 40 % of the chip |
| Rocket | well tested; vector interface | Chisel, so Java and Scala in the build; no Kria port found |
| VexiiRiscv, legend64, Muntjac | smaller | Scala build, or very new, or no port; no figure for this chip |
| Own core | fully ours | a project of its own before the first kernel text |

CVA6 with Ara needs more LUTs than the chip has (S15). Saturn's smallest published integer build, with its core, is 82,858 LUTs (S16), above our ceiling before anything else is added. So the vector unit is our own.

CVA6 and its port are fetched at a pinned commit into the build directory, never copied into this repository. Our changes to it are kept as small patches or as configuration; the vector unit needs three (D5). Every licence in the files actually used is listed first.

CVA6 used to have a dispatcher made for a vector unit. It was removed on 2026-10-23, and the pinned tree does not have it (S18). *Alternative:* an older CVA6 that still has it, with the KR260 port carried over to it. That means porting, and standing on a path its makers have given up. Only if the spike of task 6.2 fails.

### D2: Address map

| What | Address | As QEMU `virt`? |
|---|---|---|
| Timer (CLINT) | 0x0200_0000 | yes |
| Interrupt controller (PLIC) | 0x0C00_0000 | yes |
| Serial port | 0x1000_0000 | address yes, register spacing no: 4 bytes, 32-bit access (S9) |
| Memory | 0x8000_0000, 2 GiB | yes, with `-m 2G` |
| Firmware, kernel | 0x8000_0000, 0x8020_0000 | yes |
| Boot ROM | 0x0001_0000, own, a few instructions | no, QEMU's is elsewhere; the kernel never sees it |
| Device tree | placed by the loader at a fixed address inside the window; the boot ROM passes it in `a1` | same rule |
| Model block | address in `/chosen` | same rule |

The serial difference is handled by the kernel's driver (`riscv-granite-vector-v1` D9), not by another UART in the fabric. The time counter runs at half the clock (S9), so the device tree carries the rate of each clock.

The public port's boot ROM sets the serial port for one fixed clock and carries its own device tree for that clock (S28). It is replaced by our own, which touches no device and jumps to the firmware with the hart number in `a0` and the address of the loader's device tree in `a1`. Firmware and kernel set the serial port from the device tree. So one bitstream serves both clocks, with two device trees.

The port marks only the first 1 GiB as cacheable and executable (S10). Our configuration marks all 2 GiB as cacheable. Otherwise a model that reaches beyond 1 GiB would be read uncached by the scalar core.

### D3: Who owns which memory

The board has 4 GiB: a lower 2 GiB at ARM address 0 and an upper 2 GiB at 0x8_0000_0000. The RISC-V side gets the whole upper half; the fabric adds 0x7_8000_0000 to every address. The ARM side keeps the lower half.

The hand-over has one direction and one moment:

1. The RISC-V core is in reset. The loader writes firmware, kernel, device tree and model through JTAG, reads checksums back, and refuses anything that would reach past the window. A review of the public port found that such an image can wrap around into the ARM program (S11).
2. The ARM program runs from on-chip memory, maps the upper half not at all, and writes back and drops its caches.
3. Reset is released. From then on no ARM code and no debugger reads or writes the upper half. To look at it, the core is put back into reset first.

A wild RISC-V access is stopped twice:

- **By the core's memory protection (PMP).** The firmware opens only the window and the devices to the kernel. Loads, stores and instruction fetches elsewhere then fault in the core, with cause and address, before anything leaves it. OpenSBI's default opens the whole address space (S27), so its configuration has to be changed; how, and whether the 8 entries of the port are enough, is settled in task 3.1. The slowest paths of the port start at these registers (S8), so timing is checked again. The vector unit has its own port, which the PMP does not see; it checks its addresses itself (D5).
- **By the border in the fabric.** Both memory ports compare each address with the window and answer everything else with an error. This alone is not enough for the kernel: in this CVA6 a bus error on a load becomes a fault, but the error of a store or an atomic operation is dropped without a word (S27). So the border also keeps the first refused address and its direction in a register until reset. The ARM program reads it once a second, prints it, and puts the RISC-V side into reset. The chip also has protection units that could forbid the ARM side the upper half; whether they can be used here is looked up in AMD UG1085 as part of task 3.2. Until then it is a rule, not a barrier.

*Alternative:* load from the board's stock Linux. It would have to give up 2 GiB, and nobody here knows yet how without changing its SD card. Later, if ever.

### D4: Caches and order

The ports HP0 to HP3 do not look into the ARM caches, which is right, since the ARM side never touches that memory. Inside the fabric:

- The scalar data cache writes through (S10), so memory is up to date once its write buffer is empty.
- The first vector unit **loads only**. It has no store instruction. Results go back through a scalar register. So no cached copy can become stale, and a whole class of faults does not exist.
- Rule for the kernel: a `fence` after writing activations and before the first vector load of them. CVA6 retires a fence only when its store buffer and the cache's write buffer are empty, and the unit takes an instruction only when nothing older is left in the core (S26; D5, change 1). So the load starts after the stores are out, and no signal for waiting stores is needed. A test in simulation does this millions of times with random delays. Simulation cannot show how the board's memory controller orders a write at HP0 and a later read at HP1; that is looked up in AMD UG1085 and tested on the board in task 5.2.
- Weights never change after the start.

A store instruction is added only if measurements show the need, together with a way to invalidate lines of the scalar cache from outside. The pinned CVA6 has none on its AXI path; these inputs are tied to zero (S27). It would be a further change to CVA6, and is not planned.

### D5: The vector unit

- **Attachment:** CV-X-IF, the only interface the pinned CVA6 has for this (S18). It hands over the instruction and two or three scalar registers, and takes back one scalar result or a refusal. That is not enough (S26), so CVA6 gets **three small changes**:

  | # | What is missing | Change |
  |---|---|---|
  | 1 | The interface says "final" in the cycle it hands an instruction over, and never takes one back. If the core then drops and repeats it, after an interrupt or a fence, a multiply-add would count twice | A signal that the instruction is the oldest in the core. The unit takes it only then |
  | 2 | A refusal always becomes an illegal-instruction fault, and a result cannot carry a fault | A refusal may carry cause and address, for loads |
  | 3 | The unit cannot see whether address translation is on | That one bit, which the core has inside |

  Waiting costs a few cycles for each vector instruction (estimated, not measured); with long registers there are few of them. Vector status registers (`vl`, `vtype`, `vlenb`, `vstart`) are **not** added: length and type live in the unit, length setting returns the length, and `vlenb` is replaced by asking for the greatest length (`riscv-granite-vector-v1` D2). Reading them traps. The core's own vector switch stays off, so `misa` claims no V, and the field `VS` stays zero.

  A spike in simulation proves this way before the real unit is written. If the changes prove too large, the weaker form is: the kernel checks ranges before each product, turns interrupts off for short pieces of it, and a refused load shows as an illegal instruction without an address. Then the spec must be changed first, by the owner.
- **Instructions:** exactly the list `riscv-granite-vector-v1` task 6.3 produces: length setting, 8-bit loads, widening multiply and add, reduction, moves. 32-bit elements at most, no floating point, no stores. Anything else traps as an illegal instruction. This is a **subset** of Zve32x and the device tree must not claim Zve32x; it names an own string. On that string the kernel uses the integer product and runs everything else with scalar code. This choice at run time is task 5.2 of `riscv-granite-vector-v1`, and its task 6.5 proves it in QEMU.
- **Width:** 128 bits per cycle, equal to one 128-bit memory port.
- **Register length:** to be fixed in simulation between 256 and 1024 bits. Reason for 1024: a group of eight registers then holds 1,024 bytes, one whole row of activations of Granite 350M (S24), so activations are loaded once and only weights stream. At 256 bits each row of weights would need the activations loaded again in pieces, or the product cut into column blocks. Long registers cost little in the published small unit (S17).
- **Memory:** own 128-bit read port at HP1, long bursts in address order. HP0 stays with the core. HP1 and HP2 are not used together (S5).
- **Addresses:** physical. The kernel runs without translation. If translation is on, the unit refuses to load. The whole range is checked before the instruction is taken, so a fault is precise. An error from memory after that means broken hardware, not a wrong program: it goes into the register of D3, which ends the run.
- **Interrupts:** the core takes them between instructions. An instruction the unit has taken always ends, and is never repeated. The longest wait is bounded and recorded. Handlers contain no vector instruction (`riscv-granite-vector-v1` D2).
- **Dot product (O6):** an own opcode in the space RISC-V reserves for such use, off by default. Both forms of the product are in the same kernel image, and a second own string in the device tree selects this one. QEMU does not know the opcode, so there the image always takes the RVV 1.0 path. The dot-product form is therefore proven in simulation only, against the scalar sums and the same tokens, before it goes to the board. Replaced by the official instruction once ratified.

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

**Measured on 2027-01-01** (trial build on the PC, not simulated, not on a board): the public port at the commit of S7, sources unchanged, Vivado 2026.1, 64-bit configuration for Linux. Timing is met at 66.667 MHz: 0.950 ns to spare for setup, 0.010 ns for hold, no failing endpoint. One build; the spread between builds is not known.

| Part | LUTs | Registers | Block RAM (36 Kb) | DSP |
|---|---|---|---|---|
| Core with caches (its floating-point unit: 11,147 LUTs; caches: 7,405) | 48,749 | 23,927 | 24 | 27 |
| Atomic operations on the bus | 7,804 | 4,485 | 0 | 0 |
| Crossbar | 6,275 | 4,988 | 0 | 0 |
| UART, timer, interrupts, GPIO | 2,782 | 3,809 | 0 | 0 |
| Debug unit (module, JTAG, bus bridges) | 2,315 | 1,215 | 0 | 0 |
| **Whole design** (the rows above and small parts) | **67,256** | **38,675** | **28** | **27** |

- **LUTs: 14,728 are left below the ceiling of 81,984.** That is 272 fewer than the 15,000 at which task 2.4 stops. The parts around the core take about 18,500, not the 6,000 estimated above. Task 2.4 judges the build with our configuration, not this one, so nothing is decided yet; but without savings the vector unit does not fit its estimate of 15,000 to 20,000.
- **Where to save first** (not tried): the crossbar has ports for devices we do not use, and the atomic unit is the largest part outside the core. Both come before the savings in the core named above.
- **CLBs:** 12,375 of 14,640 (84.5 %) are used at least in part, though only 57.4 % of the LUTs are. Vivado packs tighter when it must, at a cost in timing that is not known.
- **Boot ROM:** a RISC-V GCC that adds a build-id note by default puts it at the first address of the ROM, where the core starts. The build meets timing and the core would run the note. The linker needs `--build-id=none`, and a check has to confirm that the reset code is at the first address.
- **Cost:** 89 minutes with 2 threads, 20 GiB of memory at the peak (shared pages counted more than once).

### D7: Clock and reset

Timing is closed for 66.667 MHz. The first runs of every new bitstream use 33.333 MHz, which gives the same serial speed of 115,200 with an error below 0.5 % (calculated, divisor 18 and 36). Then 66.667. Anything higher is a task of its own after G7. A build that misses timing is an error, not a warning, and is never loaded.

One reset for core, unit and buses, held by the ARM side. It is released only after memory and clock are up, and can be set at any time. Setting it must leave no half-finished memory transfer behind: transfers are drained or cut off at the border, shown in simulation.

### D8: Loading

Before any load the SD card with the board's own system is taken out. The load begins with a reset of the whole ARM side, without asking what runs there, so a system that is just writing to its card could damage it. Without the card the module's boot firmware still starts from flash. The person stops it at U-Boot's prompt, and the script goes on only after the typed confirmation that the card is out and the prompt is there.

JTAG over the board's own USB cable, as in the public port (S11): ARM side into JTAG start mode by script, reset, bitstream, PMU firmware (O3), clocks and memory, ARM program, images, release. All of it is volatile. Loading the real model is 353 MB in 8 bits (calculated) and its time over JTAG is unknown; the first memory session measures it with 64 MB. If it is beyond an attended session, the fallback is that the ARM program reads the model from a USB stick or a separate card made for it, read only, never the card with the board's own system. That is a change of this design and goes to the owner.

Scripts are our own. A check refuses scripts that contain a command for flash, eFuses or key memory.

### D9: The ARM program

Small, bare-metal Rust for one ARM core, running from on-chip memory. It passes characters between the fabric's serial port and the board's USB serial port, reads the chip's own temperature sensor and the border's error register, prints them once a second on lines of its own, and holds the RISC-V side in reset at the stop limit or when told to. It is the watcher, so it must not depend on the kernel under test. A hang of this program shows as a missing line, and the person present cuts the power.

### D10: Heat and fan

The chip's limit is 85 °C (S3). Warning at 70, stop at 80 °C; both are our choice. The fan is driven through the fabric (S13) and the public port does not drive it (S12). So our design drives the pin for full speed, always. Level and pin are read from the board's documents and compared with a look at the fan in the first session. The fan must be seen turning with the design loaded before any longer run.

Power is read at a meter between socket and supply. The supply chips' management bus is not touched, because a wrong write there can harm the module.

### D11: Simulation

Verilator runs the RTL with the same firmware, kernel image, device tree form and tiny model as the board. Spike checks the scalar core's instructions, and the Rust scalar form of the integer product checks the unit, sum for sum. Random tests cover lengths, alignments, delays and interrupts.

A whole Granite answer is far too long for RTL simulation (our judgement, not measured). The path is: QEMU proves the program, simulation proves the hardware on the tiny model and on single rows of the real one, the board proves both together.

### D12: What speed to expect

One token needs every weight once: 352 MB in 8 bits, 352 million products (S24, calculated). The unit does these. Everything with fractions stays on the scalar core, and the unit does not help it.

Scalar work for one token with 44 tokens in the cache (37 of the prompt and 7 of the answer). Counts are calculated from S24; cycles for each are **assumed, not measured**:

| Work | Count | Cycles each | Million cycles |
|---|---|---|---|
| Attention over the cache, multiply-adds (2 × 1,024 × 44 × 28) | 2,523,136 | 5 to 8 | 12.6 to 20.2 |
| Cache lines of 16 bytes read for it (2 × 256 × 44 × 28 × 4 bytes) | 157,696 | 20 to 50 | 3.2 to 7.9 |
| Row results: fetch, convert, scale (28 × 7,680 + 100,352) | 315,392 | 10 to 30 | 3.2 to 9.5 |
| Activations to 8 bits (28 × 5,120 + 1,024) | 144,384 | 10 to 20 | 1.4 to 2.9 |
| SiLU (28 × 2,048) | 57,344 | 30 to 100 | 1.7 to 5.7 |
| Softmax (28 × 16 × 44) | 19,712 | 30 to 100 | 0.6 to 2.0 |
| Norms, positions, additions, choice of the token | 251,904 | 3 to 20 | 1.4 to 2.7 |
| **Sum** | | | **24 to 51** |

With that, and half of the unit's time lost to waiting:

| Design | Unit alone, no loss | With losses, 44 tokens in the cache | 144 tokens |
|---|---|---|---|
| 128 bit, RVV 1.0 instructions only, 66.7 MHz | 0.8 tokens/s | 0.3 | 0.2 to 0.3 |
| 128 bit, dot product (O6 = yes), 66.7 MHz | 3.0 | 0.7 to 1.0 | 0.4 to 0.6 |
| 64 bit, dot product, 66.7 MHz | 1.5 | 0.5 to 0.6 | 0.3 to 0.4 |
| 128 bit, dot product, 100 MHz | 4.5 | 1.1 to 1.5 | 0.6 to 1.0 |

All calculated from assumptions that are not measured. Attention grows with the length of the text: 100 more tokens add 29 to 46 million cycles and more cache misses. At 0.7 to 1.0 tokens a second the 37 prompt tokens take about 40 to 55 seconds, without the dot product about two minutes. The memory itself is not the limit: 19.2 GB/s would allow 54 tokens/s. The port width times the clock is.

The cycles by operator from the simulation (task 3.5) replace the assumed ones before the vector unit is begun, and those from the board (task 5.4) replace them again.

Without the vector unit the real model would take about 53 s per token for the products alone, if one product costs 10 cycles (calculated from an assumed cost). So it is not a gate. For comparison, a fixed accelerator on the same module reaches 4.9 tokens/s with a model of 7B at 4 bits (S19). It shows what the chip can do, not what a processor of this size will.

Later steps, outside this change: 100 MHz; 4-bit weights with a 256-bit datapath behind the same port; a second port; a way to speed up attention.

## Risks / Trade-offs

- **[Core and unit miss the budget or 66.7 MHz]** → G0 gives the real size of the core first; the unit is built at 64 and 128 bits; a lower clock is accepted for the proof.
- **[The public port is withdrawn or changes]** → pinned commit with checksum, with a copy kept outside this repository; the port's facts needed here are in `sources.md`.
- **[Vivado version]** → the port was tested with 2022.2 only (S8). The build PC has 2026.1, which starts there under WSL and knows the KR260 (checked 2027-01-01). It built the port unchanged that day and met timing (D6), so 2025.2 and 2022.2 are only needed if a later design fails with it; the version is pinned in the provenance. WSL is not on AMD's list (S22), so a native system may be needed.
- **[Scalar work eats the gain]** → cycle counters per operator from G5 on, before the unit is finished.
- **[Order between core and unit]** → load-only unit, fence rule, random tests, and a test on the board for the two memory ports (D4).
- **[CV-X-IF needs more changes than the three of D5]** → spike before the real unit (task 6.2); then the weaker form or the older CVA6, as an owner decision.
- **[Fault only on hardware]** → keep 30 % free for an on-chip logic analyser; its use needs no other design.
- **[Damage to the board]** → nothing permanent, no supply bus, fan full, temperature stop, attended only.

## Open Questions

- Register length between 256 and 1024 bits: settled by simulation in task 7.3; kernel code works for all.
