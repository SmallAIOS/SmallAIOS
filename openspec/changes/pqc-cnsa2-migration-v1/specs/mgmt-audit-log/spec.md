# Spec Delta

## ADDED Requirements

### Requirement: Checkpoint bound to device and position
The signed bytes of a checkpoint SHALL consist of the fixed text `SmallAIOS audit checkpoint`, a format version, the device identifier, the number of the last record covered and the chain head.

#### Scenario: Checkpoint moved to another log
- **WHEN** a valid checkpoint of one device is placed in the log of another device or at another record number
- **THEN** the external verifier SHALL report it as invalid

#### Scenario: Unregistered device key
- **WHEN** the external verifier finds a checkpoint signed with a key that is not registered for that device
- **THEN** it SHALL report the checkpoint as invalid

## MODIFIED Requirements

### Requirement: Optional signed checkpoints
When `audit.signed_checkpoints.enabled = true` is set in `mgmt/policy.toml`, the kernel SHALL sign every Nth chain head with a device-held ML-DSA-87 key, where N is `audit.signed_checkpoints.interval` (default 1024). Signed checkpoints SHALL be appended as records with `action = "checkpoint"` and a `signature` field holding the algorithm identifier, the key identifier and the signature bytes. The kernel SHALL NOT append a checkpoint with an empty or unchecked signature.

#### Scenario: Signed checkpoint emitted at interval
- **WHEN** signed checkpoints are enabled with interval 1024
- **AND** the 1024th, 2048th, ... record is appended
- **THEN** a checkpoint record SHALL be appended immediately after, with a valid ML-DSA-87 signature over the bytes that "Checkpoint bound to device and position" defines

#### Scenario: No signing key available
- **WHEN** signed checkpoints are enabled and no signing key or no seeded random generator is available
- **THEN** the configuration SHALL be refused with an error that names the missing part
- **AND** no checkpoint record SHALL be appended

#### Scenario: Off-box verifier detects tampering
- **WHEN** an attacker rewrites a record between two checkpoints
- **THEN** an external verifier with the public key SHALL detect signature mismatch on the next checkpoint and report tampering

## RENAMED Requirements

- FROM: `### Requirement: Optional ML-DSA-65 signed checkpoints`
- TO: `### Requirement: Optional signed checkpoints`
