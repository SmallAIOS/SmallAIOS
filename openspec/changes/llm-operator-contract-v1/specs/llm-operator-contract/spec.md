# Spec Delta

## Purpose

Defines the fixed set of numerical kernels a decoder-only language model step needs, with their inputs, outputs, numeric tolerances and conformance vectors, so any back end can be checked against one contract.

## ADDED Requirements

### Requirement: Versioned kernel list
The contract SHALL define a versioned, closed list of kernels: embedding lookup, linear projection, RMS normalization, rotary position embedding, grouped-query attention with a key/value cache, gated SiLU product, scaled residual addition, and token selection (arg-max and top-k).

#### Scenario: A decoder step uses only contract kernels
- **WHEN** one decoder step of a supported Granite model is planned
- **THEN** every numerical operation in the plan MUST be a kernel from the list
- **AND** the plan MUST record the contract version it was built for

#### Scenario: Unknown kernel version
- **WHEN** a back end reports support for a contract version other than the one a plan was built for
- **THEN** planning MUST fail with an error naming both versions

### Requirement: Kernel signatures
Each kernel SHALL have a documented signature: operand shapes, element types, the weight encodings it accepts, its parameters, and its result shape. Activations SHALL be 32-bit floats.

#### Scenario: Operand shape mismatch
- **WHEN** a kernel is invoked with an operand whose shape does not satisfy its signature
- **THEN** the invocation MUST fail with an error naming the kernel and the operand
- **AND** no output buffer may be partially written

#### Scenario: Unsupported weight encoding
- **WHEN** a linear projection is requested with a weight encoding the back end did not report
- **THEN** the request MUST be rejected when the plan is bound, before any token is processed

### Requirement: Reference semantics
Each kernel SHALL have a portable scalar reference implementation that defines its result. The reference SHALL be usable without an operating system or floating-point library beyond the language core.

#### Scenario: Reference is the arbiter
- **WHEN** two back ends disagree on a kernel result
- **THEN** the one within tolerance of the scalar reference is conformant and the other is not

#### Scenario: Reference agrees with an independent implementation
- **WHEN** the float kernels of the reference are compared with an independently written implementation on the conformance inputs
- **THEN** results MUST agree within the kernel's tolerance

### Requirement: Numeric tolerance per kernel
The contract SHALL state, for each kernel and weight encoding, an absolute and a relative tolerance against the reference, and SHALL state which kernels must be exact.

#### Scenario: Float kernel within tolerance
- **WHEN** a back end's linear projection output differs from the reference by no more than the stated absolute-plus-relative bound on every element
- **THEN** the result MUST be accepted

#### Scenario: Exact kernels
- **WHEN** token selection is run on identical logits
- **THEN** arg-max MUST return the same index as the reference, with ties resolved to the lowest index
- **AND** top-k MUST return the same indices in the same order

#### Scenario: Non-finite input
- **WHEN** a kernel input contains a NaN or infinity
- **THEN** the conformance result for that kernel is defined by the reference, and a back end MUST match it in which elements are non-finite

### Requirement: Attention cache semantics
The grouped-query attention kernel SHALL append the new keys and values to a per-layer cache and attend causally over everything cached, and the cache SHALL be bounded by a capacity fixed when it is created.

#### Scenario: Step after prefill
- **WHEN** attention is run for one new position after N cached positions
- **THEN** the result MUST equal running the uncached kernel over all N+1 positions and taking the last row, within tolerance

#### Scenario: Capacity exceeded
- **WHEN** an append would exceed the cache capacity
- **THEN** the kernel MUST fail without modifying the cache

#### Scenario: Reset
- **WHEN** the cache is reset
- **THEN** the next call MUST behave as the first call on a new cache

### Requirement: Conformance vectors
The contract SHALL ship a set of conformance vectors per kernel, covering minimum shapes, shapes that are not multiples of any vector width, grouped-query ratios greater than one, every weight encoding, and cache growth across several steps.

#### Scenario: Vectors are reproducible
- **WHEN** the vector generator is re-run with the documented seed
- **THEN** it MUST reproduce the checked-in vectors bit for bit

#### Scenario: Vector set is tied to the contract version
- **WHEN** the kernel list or a signature changes
- **THEN** the contract version MUST change and the vectors MUST be regenerated

### Requirement: Conformance harness
The project SHALL provide a harness that runs every conformance vector against a back end and reports, per kernel and encoding, pass or the worst deviation.

#### Scenario: Conformant back end
- **WHEN** the harness is run against the scalar reference back end
- **THEN** every vector MUST pass

#### Scenario: Deliberately broken kernel
- **WHEN** a back end returns a result outside tolerance for one kernel
- **THEN** the harness MUST fail and name the kernel, the vector and the worst deviation

#### Scenario: Partial support
- **WHEN** a back end does not report support for a kernel or encoding
- **THEN** the harness MUST report it as unsupported rather than passed
