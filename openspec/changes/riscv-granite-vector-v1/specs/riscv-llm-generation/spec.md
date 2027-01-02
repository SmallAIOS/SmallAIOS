# Spec Delta

## Purpose

Defines how the RISC-V kernel answers a prompt with a language model that lies in memory, with plain and with vector code, and which claims an emulator run supports.

## ADDED Requirements

### Requirement: Model block in memory
The kernel SHALL take the model from one block in memory whose address and size are in the device tree. The block holds the model's files and their checksum list. No file SHALL be used before its checksum is right.

#### Scenario: Good block
- **WHEN** QEMU is given a block made from a model directory
- **THEN** the kernel lists the files and says that all checksums are right

#### Scenario: Damaged block
- **WHEN** a byte is changed, the block is cut short, a file is missing, or a length points outside the block
- **THEN** the reason is on serial, no model runs, and the kernel goes on to its idle loop

#### Scenario: No block
- **WHEN** the device tree names none
- **THEN** the kernel boots as without a model

### Requirement: Same answer as the reference
With greedy sampling, the prompt and answer tokens on RISC-V SHALL equal the recorded reference, for the tiny test model and for Granite 4.0 350M with the recorded question.

#### Scenario: Tiny model in CI
- **WHEN** CI runs the tiny model with plain code
- **THEN** prompt tokens, answer tokens and text equal the reference

#### Scenario: Granite 350M
- **WHEN** the real model is run by hand with the recorded question
- **THEN** the tokens equal the reference, and the record names commit, QEMU version and command

### Requirement: Vector code gives the same tokens at any length
With vector kernels the answer tokens SHALL equal the same reference at every tested vector length, without a rebuild.

#### Scenario: Several lengths
- **WHEN** one image runs the tiny model at vector lengths of 128, 256 and 1024 bits
- **THEN** all three runs give the reference tokens

#### Scenario: Integer vectors and scalar rest
- **WHEN** the same image runs the tiny model and Granite 350M with 8-bit weights on a processor with only the small vector extension
- **THEN** the tokens equal the reference recorded for 8-bit weights

#### Scenario: Lengths that do not divide evenly
- **WHEN** a product has a length that is no multiple of the vector length
- **THEN** the result is right and nothing outside the operands is read or written

### Requirement: Long products do not silence the kernel
Loading and generation SHALL obey the work gate, and SHALL call it at least once per stated number of products, also inside one matrix product.

#### Scenario: Stop during the output matrix
- **WHEN** work is ordered to stop during the largest product
- **THEN** generation ends before that product is complete, with the reason on serial

### Requirement: No speed claims from an emulator
Documents of this project SHALL NOT state or compare speeds measured in an emulator as if they said something about a processor.

#### Scenario: Record of a run
- **WHEN** a run in QEMU is written down
- **THEN** it states which tokens were produced, and no tokens per second

### Requirement: Shared code serves both processors
The answer code SHALL be one piece used by AArch64 and RISC-V. Moving it SHALL NOT change what the AArch64 kernel prints.

#### Scenario: AArch64 after the move
- **WHEN** the AArch64 tests with the tiny model run after the move
- **THEN** they pass without a change to the tests
