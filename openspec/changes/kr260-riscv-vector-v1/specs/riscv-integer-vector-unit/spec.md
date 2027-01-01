# Spec Delta

## Purpose

Defines the small integer vector unit beside the RISC-V core: which vector instructions it executes, how it reads memory, and that its results equal those of plain code exactly.

## ADDED Requirements

### Requirement: Written subset of RVV 1.0
The unit SHALL execute the vector instructions on a written list as RVV 1.0 defines them. Every other vector instruction SHALL raise an illegal-instruction exception. The device tree SHALL NOT claim a standard vector extension that is not complete.

#### Scenario: Listed instructions
- **WHEN** random programs of listed instructions run in simulation and on the reference model
- **THEN** registers and memory are equal after every instruction

#### Scenario: Unlisted instruction
- **WHEN** a floating-point vector instruction or a vector store is executed
- **THEN** the kernel prints an illegal-instruction fault with its address

### Requirement: Exact products
The 32-bit sums of a matrix product on the unit SHALL equal those of the scalar form bit for bit.

#### Scenario: Rows of the real model
- **WHEN** rows of Granite 350M's weights and recorded activations are multiplied in simulation
- **THEN** every sum equals the scalar one

#### Scenario: Extreme values
- **WHEN** all operands are at plus or minus 127 at the longest allowed length
- **THEN** the sum is right

### Requirement: Loads see earlier stores
After a fence, vector loads SHALL see every store the scalar core made before it.

#### Scenario: Random delays
- **WHEN** a simulation writes activations, fences and loads them with random memory delays
- **THEN** no load returns an old value

### Requirement: Faults are precise
A vector load that leaves the memory window, or runs with address translation on, SHALL raise an exception before any register changes.

#### Scenario: Load across the border
- **WHEN** a load begins inside and ends outside the window
- **THEN** the exception names it, and the target registers are unchanged

### Requirement: Interrupts are not held up
An interrupt SHALL be taken within a stated number of cycles while vector code runs, and the vector code SHALL go on correctly afterwards.

#### Scenario: Tick during products
- **WHEN** ticks arrive during a long product in simulation and on the board
- **THEN** sums are right and the longest delay is within the stated number

### Requirement: Own instructions are optional
An instruction that is not ratified SHALL be off by default, lie in the opcode space reserved for own use, and have a form with ratified instructions that gives the same result.

#### Scenario: Both forms
- **WHEN** the tiny model runs with and without the own instruction
- **THEN** the tokens are equal
