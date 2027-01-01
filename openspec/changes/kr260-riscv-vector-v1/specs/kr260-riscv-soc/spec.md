# Spec Delta

## Purpose

Defines the RISC-V system in the KR260's programmable fabric on which SmallAIOS runs: its address map, its share of the memory, clock, reset, size limit and the origin of every part.

## ADDED Requirements

### Requirement: One kernel image
The kernel image that runs in QEMU SHALL run on the simulated design and on the board without a rebuild. Differences SHALL be in the device tree only, including which vector instructions the kernel may use.

#### Scenario: Same file
- **WHEN** a gate is recorded
- **THEN** the checksum of the kernel image equals the one that passed in QEMU

#### Scenario: Own instruction in the image
- **WHEN** the image holds a form of the product with an own instruction that QEMU does not know
- **THEN** QEMU and every device tree without the string for it take the form with ratified instructions, and the own form has passed in simulation with this image before it runs on the board

#### Scenario: Two clocks
- **WHEN** one bitstream runs at 33.333 and then at 66.667 MHz
- **THEN** only the device tree and the clock setting differ, and serial text and time are right at both

### Requirement: Address map of QEMU virt
Timer, interrupt controller, serial port and memory SHALL have the base addresses of QEMU's `virt` machine.

#### Scenario: Comparison
- **WHEN** the device tree of the design is compared with that of QEMU
- **THEN** the four base addresses are equal, and every other difference is on a written list

### Requirement: Memory window with borders
The RISC-V side SHALL reach only the upper 2 GiB of the board's memory. An access outside SHALL NOT reach the memory controller. An access by the kernel outside the window and the devices SHALL fault in the core with its address. The border in the fabric SHALL stop whatever passes the core, and SHALL keep the first refused address until reset.

#### Scenario: Load or store past the end
- **WHEN** the kernel loads from or stores to an address outside the window, in simulation and on the board
- **THEN** it prints a load or store fault with that address, and the ARM program goes on

#### Scenario: Vector load past the end
- **WHEN** a vector load touches an address outside the window
- **THEN** the kernel prints a load fault with the first address outside

#### Scenario: Store that the core lets through
- **WHEN** a test in machine mode stores outside the window, where the core reports nothing
- **THEN** ARM memory is unchanged, the ARM program prints the address from the border's register and puts the RISC-V side into reset

### Requirement: One owner at a time
While the RISC-V side is out of reset, no ARM code and no debugger SHALL access its window. Images SHALL be written and checked only while it is in reset.

#### Scenario: Image too large
- **WHEN** an image would reach past the end of the window
- **THEN** the loader refuses it before it writes anything

#### Scenario: Look at memory
- **WHEN** memory is to be read through the debugger
- **THEN** the script puts the RISC-V side into reset first

### Requirement: Reset at any time
The ARM side SHALL be able to put the whole RISC-V system into reset at any time, without blocking the memory controller, and to start it again.

#### Scenario: Reset during transfers
- **WHEN** reset is set while both memory ports are busy
- **THEN** no transfer stays unfinished, and the next start passes the memory test

### Requirement: Clock starts low
Every new bitstream SHALL run at half of its timed clock first. A design that misses timing SHALL NOT be loaded.

#### Scenario: Timing missed
- **WHEN** the build reports negative slack
- **THEN** the build fails and the load script refuses its output

### Requirement: Thirty percent stay free
The design SHALL use at most 81,984 LUTs, 100 block RAMs, 44 UltraRAMs and 873 DSP slices, 70 % of the K26. More SHALL need a recorded decision of the owner.

#### Scenario: Build report
- **WHEN** a build ends
- **THEN** use of each resource is recorded, and the build fails above a limit

### Requirement: Origin of every part is known
The repository SHALL hold own sources, and for everything else a pinned version, checksum and licence. Bitstreams, vendor files, third-party sources and model weights SHALL NOT be committed.

#### Scenario: Build from a clean checkout
- **WHEN** the build is started
- **THEN** each download is compared with its checksum, and a difference stops it

#### Scenario: Which design is loaded
- **WHEN** the kernel boots on the board
- **THEN** it prints the design's version, read from the design, and it matches the provenance record
