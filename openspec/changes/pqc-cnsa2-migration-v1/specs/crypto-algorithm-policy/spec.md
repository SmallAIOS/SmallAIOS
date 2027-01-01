# Spec Delta

## ADDED Requirements

### Requirement: Algorithm identifiers
Every stored or transmitted signature, key and digest format owned by this project SHALL carry an algorithm identifier. An identifier SHALL never be given a second meaning.

#### Scenario: Unknown identifier
- **WHEN** a reader finds an algorithm identifier that it does not know
- **THEN** it SHALL refuse the item
- **AND** it SHALL NOT guess the algorithm from the length of the data

#### Scenario: Reserved identifier
- **WHEN** an item uses the identifier reserved for XMSS and the build has no verifier for it
- **THEN** the item SHALL be refused as unsupported

### Requirement: Acceptance is decided by the verifier
For each purpose, the build SHALL define the set of accepted algorithms. Data under verification SHALL NOT be able to widen that set.

#### Scenario: Weaker algorithm offered
- **WHEN** a kernel image, update, model, policy or release carries only an Ed25519 signature
- **THEN** verification SHALL fail, even if that signature is mathematically valid

#### Scenario: Extra signature
- **WHEN** an item carries a valid required signature and a second signature that the policy does not require
- **THEN** the required signature SHALL decide the result

### Requirement: Default and CNSA 2.0 profiles
The system SHALL offer two profiles. `default` SHALL use ML-DSA-87 for signed artifacts and X25519MLKEM768 for TLS. `cnsa2` SHALL accept only ML-KEM-1024, ML-DSA-87, AES-256 and SHA-384 or SHA-512 for signed artifacts and TLS. Both profiles SHALL accept LMS only as `signing-key-lifecycle` defines for an emergency.

#### Scenario: Active profile is visible
- **WHEN** an operator reads the system status
- **THEN** the active profile SHALL be shown

#### Scenario: Configuration conflicts with the profile
- **WHEN** the profile is `cnsa2` and another setting asks for an algorithm outside it
- **THEN** the configuration SHALL be refused with an error that names the setting

### Requirement: Inventory is kept complete
CI SHALL detect uses of cryptography that are missing from the inventory.

#### Scenario: New use without an entry
- **WHEN** a pull request adds a use of a cryptographic primitive in a crate that the inventory does not list for it
- **THEN** the inventory check SHALL fail and SHALL name the file
