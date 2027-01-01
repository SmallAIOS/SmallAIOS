# Spec Delta

## Purpose

Defines what the RISC-V kernel provides before any work runs on it: visible faults, enabled processor units, heap, clock and tick, with all addresses and rates taken from the device tree.

## ADDED Requirements

### Requirement: Faults are reported and stop the kernel
An exception the kernel does not handle SHALL print its cause, the address of the instruction and the fault value on the serial port, and SHALL stop the kernel. It SHALL NOT return to the same instruction.

#### Scenario: Illegal instruction
- **WHEN** a test build runs an illegal instruction
- **THEN** one fatal line with cause, instruction address and value is on serial, and nothing follows it

#### Scenario: Access outside memory
- **WHEN** a test build reads an address where nothing answers
- **THEN** the fatal line names a load fault and that address

### Requirement: Any first hart boots
The first hart the firmware starts SHALL boot the kernel, whatever its number. All others SHALL stay parked.

#### Scenario: Firmware picks another hart
- **WHEN** QEMU starts with four harts and the firmware chooses one that is not hart 0
- **THEN** the kernel boots once and prints that hart's number

### Requirement: Units are enabled by the kernel
The kernel SHALL enable the floating-point unit itself. It SHALL enable the vector unit when the build has vector kernels and the device tree names a vector extension, and print the vector length. It SHALL choose at start, from the device tree and without a rebuild, whether all vector kernels run, only the integer product, or none, and SHALL print the choice. Without a full vector extension no floating-point vector instruction SHALL be executed.

#### Scenario: Firmware leaves the vector unit off
- **WHEN** a vector build starts on a processor with a small vector extension that the firmware did not enable
- **THEN** the vector length is printed and vector kernels work

#### Scenario: No vector unit
- **WHEN** a vector build starts on a processor without one
- **THEN** a message says so, the model runs with scalar code, and no illegal instruction occurs

#### Scenario: Integer vectors only
- **WHEN** the device tree names a small vector extension or the own string of the KR260 design
- **THEN** only the integer product uses vectors, and every other kernel runs scalar code

#### Scenario: Unit without status registers
- **WHEN** the vector unit has no `vlenb` and the field `VS` reads zero
- **THEN** the kernel still finds the vector length and uses the integer product

### Requirement: Interrupts preserve the interrupted work
An interrupt SHALL leave all integer and floating-point state of the interrupted code unchanged. No vector instruction SHALL exist in the kernel image outside the named vector kernels.

#### Scenario: Tick during a computation
- **WHEN** a test computes with all floating-point registers while ticks arrive
- **THEN** the result equals the one without ticks

#### Scenario: Stray vector instruction
- **WHEN** a function outside the list contains a vector instruction
- **THEN** the image check fails and names the function

### Requirement: Heap avoids everything in use
The heap SHALL lie in memory the device tree declares, and SHALL NOT overlap firmware, reserved ranges, kernel image, stacks, device tree or model block.

#### Scenario: Model in the middle of memory
- **WHEN** a model block lies inside the memory range
- **THEN** the heap is the largest free region beside it, and its borders are printed

### Requirement: Clock and tick
The kernel SHALL keep time with the processor's time counter at the rate the device tree gives, and SHALL run a periodic tick through the firmware's timer call. A heartbeat line SHALL appear about once a second, also while work runs.

#### Scenario: Heartbeat
- **WHEN** the kernel runs for a minute
- **THEN** the heartbeats are numbered without a gap, and their time agrees with the PC's clock within 5 %

#### Scenario: No rate in the device tree
- **WHEN** the rate is missing or zero
- **THEN** the kernel says so and starts no tick

### Requirement: Devices come from the device tree
The address, register spacing, access width, clock and speed of the serial port SHALL come from the device tree. One kernel image SHALL serve machines that differ in these.

#### Scenario: Registers four bytes apart
- **WHEN** the device tree gives a spacing of four bytes and 32-bit access
- **THEN** the driver makes only 32-bit accesses at those addresses, shown by a test on the PC

#### Scenario: QEMU
- **WHEN** the kernel boots on QEMU's `virt` machine
- **THEN** the existing smoke test passes unchanged
