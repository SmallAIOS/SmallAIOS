# Spec Delta

## Purpose

Provides vectorized CPU implementations of the LLM operator contract for AArch64 (NEON) and RISC-V (vector extension) that are checked against the same conformance vectors as the scalar reference.

## ADDED Requirements

### Requirement: NEON kernels
The CPU back end SHALL provide NEON implementations of the contract's linear projection (every supported weight encoding), RMS normalization, rotary embedding, attention score and mixing loops, and gated SiLU product for AArch64.

#### Scenario: NEON conformance
- **WHEN** the conformance harness runs against the CPU back end built for AArch64 with NEON kernels selected
- **THEN** every vector MUST pass

#### Scenario: Lengths that are not a multiple of the vector width
- **WHEN** a kernel is run on a dimension that is not a multiple of the vector width
- **THEN** the result MUST be within tolerance and no element outside the operand buffers may be read or written

### Requirement: RISC-V vector kernels
The CPU back end SHALL provide RISC-V vector-extension implementations of the same kernels, correct for any vector length the hardware reports.

#### Scenario: RVV conformance at more than one vector length
- **WHEN** the conformance harness runs under emulation at two different vector lengths
- **THEN** every vector MUST pass at both

### Requirement: Build-time selection with scalar fallback
The vectorized kernels SHALL be selected at build time, and the scalar reference SHALL remain available in every build.

#### Scenario: Default build
- **WHEN** the workspace is built with default features for any target
- **THEN** only scalar kernels are used and no target-specific instruction is emitted by this capability

#### Scenario: Vector kernels requested for the wrong architecture
- **WHEN** NEON kernels are requested for a non-AArch64 target, or RVV kernels for a non-RISC-V target
- **THEN** the build MUST fail with a message naming the feature and the target

#### Scenario: Selected kernels are reported
- **WHEN** the CPU back end's capabilities are queried
- **THEN** they MUST state which kernel family (scalar, NEON, RVV) is in use

### Requirement: Freestanding operation
The vectorized kernels SHALL build for the project's bare-metal AArch64 and RISC-V targets without an operating system.

#### Scenario: Bare-metal build
- **WHEN** the CPU back end is compiled for the bare-metal AArch64 target with NEON kernels and for the bare-metal RISC-V target with RVV kernels
- **THEN** both builds MUST succeed without the standard library

### Requirement: Emulated conformance in CI
CI SHALL run the conformance harness for the NEON and RVV builds under emulation on every pull request that touches the kernels or the contract.

#### Scenario: Emulated run executes tests
- **WHEN** the emulated conformance job runs
- **THEN** it MUST execute a non-zero number of conformance vectors per architecture and fail if any fails

### Requirement: Measured benefit
The project SHALL record decode throughput of the pinned Granite checkpoint with scalar and with NEON kernels on the same AArch64 machine.

#### Scenario: Benchmark record
- **WHEN** NEON kernels are declared complete
- **THEN** the benchmark document MUST state machine, build profile, and tokens per second for both kernel families
- **AND** the NEON figure MUST be higher than the scalar figure
