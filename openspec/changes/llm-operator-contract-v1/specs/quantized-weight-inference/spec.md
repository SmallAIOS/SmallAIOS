# Spec Delta

## Purpose

Lets decoder weights be stored and used in 8-bit and 4-bit form from file to kernel, so models too large for full-precision weights fit in memory.

## ADDED Requirements

### Requirement: Quantized weight encodings
The contract SHALL define an 8-bit and a 4-bit weight encoding for linear-projection weights, each with a documented layout and a documented formula giving the real value of every element.

#### Scenario: Decoding is unambiguous
- **WHEN** two implementations decode the same encoded weight
- **THEN** they MUST obtain bit-identical 32-bit float values

#### Scenario: Malformed encoded tensor
- **WHEN** an encoded weight's data length, scale count or declared shape are inconsistent
- **THEN** loading MUST fail naming the tensor, before any inference

### Requirement: Offline conversion
The project SHALL provide a host tool that converts a supported full-precision model directory to a quantized one deterministically.

#### Scenario: Deterministic output
- **WHEN** the same input directory is converted twice with the same options
- **THEN** the output files MUST be byte-identical

#### Scenario: Provenance recorded
- **WHEN** a model is converted
- **THEN** the output MUST record the source weight file's digest, the encoding, and the tool version

#### Scenario: Tensors that stay full precision
- **WHEN** a model is converted
- **THEN** normalization weights MUST remain in floating point
- **AND** the output MUST state for every tensor which encoding it uses

### Requirement: Quantized linear projection without expansion
The linear-projection kernel SHALL operate on encoded weights directly, without materializing a full-precision copy of the weight.

#### Scenario: Memory stays near the encoded size
- **WHEN** a 4-bit model is loaded and run
- **THEN** peak resident memory attributable to weights MUST NOT exceed the encoded weight size by more than 10%

#### Scenario: Kernel matches decode-then-multiply
- **WHEN** a quantized linear projection is compared with decoding the weight and running the float reference
- **THEN** the results MUST agree within the tolerance the contract states for that encoding

### Requirement: Quantized models load like any other
A quantized model directory SHALL load through the same session interface as a full-precision one, and the memory budget SHALL be evaluated against its encoded size.

#### Scenario: Budget uses encoded size
- **WHEN** a quantized model whose full-precision size exceeds the model budget but whose encoded size does not is loaded
- **THEN** loading MUST succeed

#### Scenario: Back end lacks the encoding
- **WHEN** no configured back end supports the model's encoding
- **THEN** session creation MUST fail naming the encoding

### Requirement: Recorded accuracy impact
The project SHALL record, for the pinned Granite checkpoint, how each quantized encoding changes the model's output relative to full precision.

#### Scenario: 8-bit keeps the reference answer
- **WHEN** the reference prompt is decoded greedily with the 8-bit model
- **THEN** the generated text MUST equal the full-precision reference answer

#### Scenario: 4-bit agreement is reported
- **WHEN** the 4-bit model is evaluated on the fixture prompts
- **THEN** the benchmark document MUST state the fraction of positions where its top token equals the full-precision top token
