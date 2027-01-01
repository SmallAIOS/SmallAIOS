# Spec Delta

## ADDED Requirements

### Requirement: No Checkpoint Without a Signature
The kernel SHALL NOT append a checkpoint with an empty or unchecked signature. Signed checkpoints SHALL be off by default in a build that has no signer.

#### Scenario: No signing key available
- **WHEN** signed checkpoints are enabled and no signing key or no seeded random generator is available
- **THEN** the configuration SHALL be refused with an error that names the missing part
- **AND** no checkpoint record SHALL be appended

#### Scenario: Default configuration
- **WHEN** the default configuration is loaded in a build that has no signer
- **THEN** it SHALL be accepted with signed checkpoints off
