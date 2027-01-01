# Spec Delta

## ADDED Requirements

### Requirement: Decoder sessions execute through the back-end boundary
A CPU decoder session for a supported safetensors model SHALL execute each step as contract kernel calls dispatched through the execution back-end boundary.

#### Scenario: Reference output is preserved
- **WHEN** the pinned Granite checkpoint is decoded through the boundary with the scalar CPU back end
- **THEN** logits MUST match the stored reference within the tolerance already required for that checkpoint
- **AND** the greedy answer to the reference prompt MUST be unchanged

#### Scenario: Chat endpoints are unaffected
- **WHEN** the container serves a chat request for a model running through the boundary
- **THEN** responses and streaming events MUST have the same form as before this change

#### Scenario: Session without an operating system
- **WHEN** a decoder session is built from weights already in memory
- **THEN** it MUST NOT require a filesystem or memory mapping
