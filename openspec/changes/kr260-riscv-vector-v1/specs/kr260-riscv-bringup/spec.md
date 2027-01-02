# Spec Delta

## Purpose

Defines the steps by which SmallAIOS is brought to an answer on the RISC-V system in the KR260, what proves each step, and what is recorded.

## ADDED Requirements

### Requirement: Gates in order
Gates G0 to G7 SHALL be passed in order. A gate is passed when its proof is recorded with date, checksums and serial log. A new bitstream SHALL pass G2 to G4 again before later gates.

#### Scenario: Gate not recorded
- **WHEN** the next step is to start and the record of the gate before is missing
- **THEN** the step does not start

### Requirement: Simulation first
No design SHALL be loaded on the board before the same sources have booted the same kernel image in simulation.

#### Scenario: Changed source
- **WHEN** a source of the design changes after the last simulation
- **THEN** the load script refuses the bitstream until simulation has passed again

### Requirement: Kernel text and tick
The kernel SHALL print its start messages on the board and then keep its heartbeat.

#### Scenario: Ten minutes
- **WHEN** the kernel runs for 10 minutes on the board
- **THEN** no heartbeat is missing and the time agrees with the PC's clock within 1 %

### Requirement: Memory proven before use
Before a model is loaded, a test on the RISC-V core SHALL write and read all of the window it does not itself occupy, with address-dependent patterns, and report read speed of each port.

#### Scenario: Whole window
- **WHEN** the test ends without an error at the timed clock
- **THEN** tested range, patterns and speeds are recorded

#### Scenario: Error
- **WHEN** a value differs
- **THEN** address, expected and read value are printed, and the gate is not passed

### Requirement: Same tokens as in QEMU
The tiny model, scalar and with vectors, and Granite 350M with 8-bit weights SHALL give the recorded reference tokens on the board.

#### Scenario: Granite answers
- **WHEN** Granite 350M gets the recorded question on the board
- **THEN** the tokens equal the reference, and no Linux runs on any core

#### Scenario: Different tokens
- **WHEN** the board's tokens differ from those in QEMU
- **THEN** the run counts as failed, also if the text reads well

### Requirement: Measured numbers only
The record of an answer SHALL state tokens per second for prompt and answer, cycles by operator, clock, resource use, highest temperature and power, all measured in that run. Estimates SHALL NOT be quoted as results.

#### Scenario: Record
- **WHEN** G7 is passed
- **THEN** the numbers are in `docs/benchmarks/` beside the estimates of this plan, with the difference explained
