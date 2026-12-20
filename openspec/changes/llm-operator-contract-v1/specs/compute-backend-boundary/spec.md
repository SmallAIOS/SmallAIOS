# Spec Delta

## Purpose

Defines the single interface through which the runtime hands numerical work to a CPU, GPU, add-in accelerator or memory-mapped FPGA accelerator, and how a back end declares what it can do.

## ADDED Requirements

### Requirement: One execution boundary
The workspace SHALL define exactly one execution back-end interface, available to every layer without depending on the ONNX runtime, and the CPU SHALL be an implementation of it rather than a separate path.

#### Scenario: CPU is a back end
- **WHEN** a decoder session is created with no accelerator configured
- **THEN** it MUST run through the same interface using the CPU back end

#### Scenario: No second dispatch trait
- **WHEN** another change proposes an accelerator abstraction
- **THEN** it MUST implement or extend this interface rather than define a parallel one

### Requirement: Capability discovery
A back end SHALL report its contract version, the kernels and weight encodings it supports, its device class, and its memory capacity, without executing any kernel.

#### Scenario: Query before use
- **WHEN** the runtime queries a back end's capabilities
- **THEN** the answer MUST be available before any weight is uploaded or kernel executed

#### Scenario: Device absent
- **WHEN** a back end's device is not present
- **THEN** probing MUST return an unavailable result without panicking or blocking

### Requirement: Device classes beyond GPU vendors
The back-end type identification SHALL distinguish at least CPU, vendor GPU families, memory-mapped FPGA accelerator, add-in accelerator card, and neural processing unit, and SHALL be extensible without breaking existing back ends.

#### Scenario: FPGA back end identifies itself
- **WHEN** a memory-mapped FPGA accelerator back end reports its device information
- **THEN** its type MUST be distinguishable from every GPU family and from the CPU

### Requirement: Static binding with ordered fallback
The runtime SHALL bind each planned kernel call to a back end when the session is created, choosing the first configured back end that supports it, and SHALL fail session creation if none does.

#### Scenario: Accelerator covers part of the plan
- **WHEN** the first back end supports linear projection only and the CPU back end is configured after it
- **THEN** linear projections MUST be bound to the first back end and every other kernel to the CPU back end

#### Scenario: Nothing supports a kernel
- **WHEN** no configured back end supports a kernel in the plan
- **THEN** session creation MUST fail naming the kernel and encoding

### Requirement: Resident weights and state
A back end SHALL be able to take ownership of a weight once, at session creation, and refer to it by handle afterwards; the same SHALL hold for the attention cache. The runtime SHALL NOT assume weights or cache contents are readable from host memory.

#### Scenario: Weight uploaded once
- **WHEN** a session runs many steps
- **THEN** each weight MUST be handed to its back end exactly once

#### Scenario: Activation crosses back ends
- **WHEN** consecutive kernel calls are bound to different back ends
- **THEN** the runtime MUST transfer the activation between them and the result MUST be within tolerance of single-back-end execution

#### Scenario: Weight exceeds device memory
- **WHEN** a back end cannot hold a weight within its reported capacity
- **THEN** session creation MUST fail with an error naming the weight and the capacity

### Requirement: Runtime failure fallback
When a kernel call fails on its bound back end with a recoverable error, the runtime SHALL retry it on the next configured back end that supports it, and SHALL record the fallback.

#### Scenario: Recoverable failure
- **WHEN** an accelerator returns a recoverable error for a kernel call and the CPU back end supports that kernel
- **THEN** the call MUST complete on the CPU back end
- **AND** the fallback MUST be counted and observable

#### Scenario: No fallback available
- **WHEN** no other back end supports the failed kernel
- **THEN** the step MUST fail and the session's cache MUST be left as it was before the step

### Requirement: Existing GPU device interface is retained beneath the boundary
The existing device-memory and kernel-launch interface for GPU vendors SHALL remain available as a building block for GPU back ends, and SHALL NOT be a second dispatch boundary for the runtime.

#### Scenario: CUDA path unaffected
- **WHEN** the existing CUDA container path is built and tested after this change
- **THEN** its tests MUST pass unchanged
