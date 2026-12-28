## Purpose

Defines how work gets onto the Orin's GPU on the bare board, what the GPU may reach in memory, when a result counts as finished, and how Granite runs on it.

## ADDED Requirements

### Requirement: The GPU reaches only memory set aside for it
Every GPU page table entry SHALL point into memory that was registered for the GPU, and SHALL be read-only where the GPU only reads. Before a channel uses new tables, a separate check SHALL list all memory they reach, and the channel SHALL NOT start unless that equals the registered memory. The heap, the kernel and its page tables SHALL never be registered.

#### Scenario: Entry outside the registered memory
- **WHEN** a table reaches one page more than was registered
- **THEN** the channel does not start and serial names the address

#### Scenario: Stray write
- **WHEN** a guard band beside GPU memory has changed after a step
- **THEN** the step fails, serial shows where, and the board switches off

### Requirement: Memory given to GPU firmware is not reused
Memory handed to signed firmware SHALL NOT be used for anything else until the next boot, whether the firmware succeeded, failed or timed out.

#### Scenario: Timeout
- **WHEN** a firmware program does not answer in time
- **THEN** its memory is neither freed nor written by the kernel afterwards

### Requirement: Copy before compute
The first use of a channel SHALL be a copy between two buffers inside the GPU's own memory. It SHALL count as passed only if the target equals the source and the bytes around both are unchanged. A copy from memory above 0x280000000 SHALL pass before anything the GPU uses is placed there.

#### Scenario: High memory does not work
- **WHEN** the copy from high memory fails and the low one passed
- **THEN** GPU data stays below that address and serial says so

### Requirement: Kernel images are checked before they are loaded
The kernel SHALL accept only GPU kernel images of the one format version it knows, and SHALL refuse an image with a wrong checksum, sizes beyond the file, or unknown entries. A refused image SHALL NOT reach GPU memory.

#### Scenario: Other compiler version
- **WHEN** an image was made by a compiler with another format version
- **THEN** it is refused and serial shows both versions

### Requirement: A result counts only when it is in memory
A launch SHALL count as finished only when the GPU kernel has ended and its writes are visible to the CPU.

#### Scenario: Long kernel that writes last
- **WHEN** a kernel writes its result at the very end of a long run
- **THEN** the CPU never sees the launch as finished with an old value in the buffer

### Requirement: Launches obey the temperature rules
Each launch SHALL hold a permit from the work gate, and the gate SHALL be asked between launches. One launch SHALL be planned to take at most 1 second, and no second one SHALL run at the same time. Work told to stop SHALL end within 10 seconds, or the board switches off. GPU core clocks SHALL stay at or below 408 MHz until the matrix product test has passed on the board, and SHALL never be requested above 918 MHz.

#### Scenario: Chip gets too hot
- **WHEN** the monitor orders work to stop during a run
- **THEN** no further launch starts, and serial shows the reason

#### Scenario: Kernel that never ends
- **WHEN** a launch passes its limit
- **THEN** the kernel stops the channel, prints the fault registers, and switches the board off if that does not succeed in time

### Requirement: Load stays within the power supply
GPU work SHALL be planned for at most 35 W at the board's 19 V, 2.34 A supply. GPU core clocks above 408 MHz, or a memory rate above the one UEFI leaves, SHALL be used only after the power of the same load was measured. Only one CPU core SHALL work while the GPU does.

#### Scenario: Next clock stage not measured
- **WHEN** no measurement is recorded for a clock stage
- **THEN** the image does not offer that stage

### Requirement: Same answer as the reference
Each GPU kernel SHALL match the CPU's result within a stated tolerance on shared test vectors before it is used for a model. Granite 4.0 350M on the GPU SHALL give the recorded reference tokens for the reference prompt with greedy sampling. If a GPU kernel is missing or fails its vectors, the model SHALL NOT silently use it.

#### Scenario: Reference prompt
- **WHEN** Granite 350M gets the reference prompt on the board
- **THEN** the token ids equal the reference, and serial says which kernels ran on the GPU

#### Scenario: Speed change
- **WHEN** a clock rate or batching is changed for speed
- **THEN** the speed is reported only if the tokens still equal the reference

### Requirement: Speed reported from measurement
After an answer the kernel SHALL print tokens, times, tokens per second, GPU and memory rates as reported by the power controller, and the highest temperature, all from that run.

#### Scenario: Report
- **WHEN** an answer is complete
- **THEN** these values are on serial
