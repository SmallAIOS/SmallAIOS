# Spec Delta

## Purpose

Defines the single signed format for kernel images, updates, models, policy and releases, and the rules for accepting or refusing a signed item.

## ADDED Requirements

### Requirement: One envelope for all signed artifacts
Kernel images, filesystem images, deltas, models, policy files, key manifests and releases SHALL use one signed format. Its signed statement SHALL contain the purpose, artifact name, digest algorithm, payload length, payload digest and security version, and for images and deltas also the processor architecture and board.

#### Scenario: Every statement field is protected
- **WHEN** any single bit of the statement, the payload or the required signature is changed
- **THEN** verification SHALL fail

### Requirement: Signed bytes are unambiguous
The purpose SHALL be exactly one of `kernel-image`, `filesystem-image`, `delta`, `model`, `policy`, `key-manifest` and `release`. The signed bytes SHALL begin with the fixed text `SmallAIOS signed statement` followed by the format version.

#### Scenario: Purpose mix-up
- **WHEN** an envelope signed for the purpose `model` is presented where a kernel image is expected, or one for `filesystem-image` where a `kernel-image` is expected
- **THEN** verification SHALL fail

#### Scenario: Format version changed
- **WHEN** the format version of a signed envelope is changed
- **THEN** verification SHALL fail, because the version is part of the signed bytes

### Requirement: Artifact identity is checked
The verifier SHALL compare the signed artifact name with the name it asked for, and the signed architecture and board with its own. A difference SHALL make verification fail.

#### Scenario: Model swapped
- **WHEN** a validly signed model named "A" is stored where "B" is expected
- **THEN** loading SHALL fail

#### Scenario: Image for another board
- **WHEN** a validly signed kernel or filesystem image for another architecture or board is presented
- **THEN** it SHALL be refused before it is written or marked as bootable

### Requirement: Algorithm comes from the trusted key
The verifier SHALL take the signature algorithm from the entry of the trusted key. The algorithm identifier in the envelope SHALL only be compared with it.

#### Scenario: Envelope names another algorithm
- **WHEN** an envelope names a trusted key together with an algorithm other than the one in that key's entry
- **THEN** the envelope SHALL be refused

### Requirement: Artifacts of several files
An envelope SHALL be able to cover a list of files with name, length and digest for each.

#### Scenario: Model directory
- **WHEN** a model consists of weights, configuration and tokenizer files
- **THEN** a changed, missing or additional file in the directory SHALL cause the load to fail

#### Scenario: Unsafe file name
- **WHEN** a listed name is absolute, contains a parent-directory part or appears twice
- **THEN** the envelope SHALL be refused

### Requirement: Strict parsing
The envelope reader SHALL accept exactly one encoding of each envelope. It SHALL check all lengths before use and SHALL NOT panic on any input.

#### Scenario: Malformed envelope
- **WHEN** an envelope has trailing bytes, duplicate signature entries, an unknown format version or a length that exceeds the input
- **THEN** the reader SHALL return an error

### Requirement: Verification before use
No byte of a signed artifact SHALL be executed, mounted, applied or used as a model or policy before verification has succeeded for the data that will be used.

#### Scenario: Next kernel image
- **WHEN** an update delivers a new kernel image
- **THEN** the running system SHALL verify it before it marks the image as the next one to boot

#### Scenario: File changes after the check
- **WHEN** a file on storage changes between verification and use
- **THEN** the changed data SHALL NOT be used

### Requirement: Enforcement is the default in verified builds
Builds with verified boot SHALL refuse unsigned artifacts by default. Development settings that allow them SHALL mark the item as "not verified".

#### Scenario: Signature removed
- **WHEN** the signature is removed from a signed model and the policy is to enforce
- **THEN** the model SHALL NOT load

#### Scenario: Development setting
- **WHEN** the policy is to warn only and an unsigned model is loaded
- **THEN** the model SHALL load
- **AND** log, measurement record and system status SHALL say "not verified"
