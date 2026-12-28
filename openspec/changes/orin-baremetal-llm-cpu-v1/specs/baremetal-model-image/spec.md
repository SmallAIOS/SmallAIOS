## Purpose

Defines how a language model gets into memory on a machine without an operating system: which files, who reads them, and what is checked before they are used.

## ADDED Requirements

### Requirement: Model files read before leaving UEFI
A kernel built with model support SHALL read a model from the directory `model` on the volume it was started from, through UEFI's file service, and SHALL finish and close all files before it reads the final memory map. The weights SHALL stay where they were read to, in memory that neither the heap nor anything else uses.

#### Scenario: Model on the stick
- **WHEN** the board starts from a stick with a complete model directory
- **THEN** the serial port names each file, its size and the time it took, and the kernel leaves UEFI as it does without a model

#### Scenario: Heap apart from the weights
- **WHEN** the heap is set up after leaving UEFI
- **THEN** it does not overlap any model file

### Requirement: No model never stops the boot
A missing, incomplete, unreadable or too large model SHALL NOT stop the boot. The kernel SHALL free what it had allocated, name the reason on serial, and go on without a model. Reading SHALL report progress at least every 10 seconds of a long file.

#### Scenario: No model directory
- **WHEN** the stick has no model directory
- **THEN** one line says so and the kernel boots as before

#### Scenario: Not enough memory
- **WHEN** a file is larger than the memory UEFI can give
- **THEN** the kernel says how much was needed, frees the rest and boots without a model

#### Scenario: File ends early
- **WHEN** fewer bytes arrive than the file is said to have
- **THEN** the model is not used

### Requirement: Files checked before use
Each file SHALL be compared with a SHA-256 value from a manifest in the same directory before any of its content is parsed. A difference SHALL mean no model. The kernel SHALL open only the manifest and the files it names, and the prompt file; it SHALL ignore everything else in the directory, such as a licence. The documentation SHALL say that this finds damage and not tampering, because the manifest comes from the same stick.

#### Scenario: File not in the manifest
- **WHEN** the directory holds a file that the manifest does not name
- **THEN** the kernel does not open it, and uses the model without it

#### Scenario: Damaged weights
- **WHEN** one byte of the weights differs
- **THEN** the kernel names the file, uses no part of the model and boots without it

### Requirement: Models are not part of the repository
Model weights SHALL NOT be committed. A script SHALL build the model directory from a named public model and revision, check the published checksum, write the manifest, and keep the model's licence with it.

#### Scenario: Building the directory
- **WHEN** the script is run for a listed model
- **THEN** it produces the directory with manifest and licence, or fails if a checksum differs
