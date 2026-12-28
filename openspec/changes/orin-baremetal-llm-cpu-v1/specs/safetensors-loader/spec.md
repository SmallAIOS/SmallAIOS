## ADDED Requirements

### Requirement: Loading from memory without a standard library
The safetensors reader, the model configuration parser and the CPU decoder session SHALL work on byte slices in a build without the standard library. Offsets and sizes SHALL be checked as they are for files. Opening files by path SHALL remain available where the standard library is.

#### Scenario: Same result from file and memory
- **WHEN** the same model is opened from files and from byte slices
- **THEN** both give identical logits

#### Scenario: Build without the standard library
- **WHEN** the loader is built for a bare-metal target
- **THEN** it builds without the standard library and without a memory-mapping dependency
