## ADDED Requirements

### Requirement: Loading from memory without a standard library
The safetensors reader, the model configuration parser and the CPU decoder session SHALL work on byte slices in a build without the standard library. Offsets and sizes SHALL be checked as they are for files. Opening files by path SHALL remain available where the standard library is.

#### Scenario: Same result from file and memory
- **WHEN** the same model is opened from files and from byte slices
- **THEN** both give identical logits

#### Scenario: Build without the standard library
- **WHEN** the loader is built for a bare-metal target
- **THEN** it builds without the standard library and without a memory-mapping dependency

### Requirement: Model files parsed within limits
Parsing a model's JSON, wherever it comes from, SHALL refuse more than 64 levels of nesting with an error. Loading from memory SHALL also refuse a configuration, a shard index or a weight file header of more than 1 MiB, and SHALL let its caller look after other things meanwhile and end it.

#### Scenario: Deep nesting
- **WHEN** a configuration, tokenizer or weight file header holds 100,000 nested arrays
- **THEN** loading fails with an error that says so, and nothing overflows

#### Scenario: Caller ends loading
- **WHEN** the caller answers that loading shall not go on
- **THEN** loading ends with an error of its own and leaves nothing behind
