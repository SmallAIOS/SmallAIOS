# Spec Delta

## ADDED Requirements

### Requirement: Ban List Follows New Binding Crates
The ban list in `deny.toml` SHALL also name `aws-lc-rs`, `aws-lc-sys`, `aws-lc-fips-sys`, `wolfssl-wolfcrypt`, `wolfcrypt`, `wolfcrypt-rs`, `mlkem-native`, `pqcrypto-kyber`, `pqcrypto-dilithium`, `pqcrypto-mlkem`, `pqcrypto-mldsa`, `pqcrypto-internals` and `oqs-sys`, and SHALL be extended when a further C or C++ crypto binding becomes known.

#### Scenario: Newer binding crate added
- **WHEN** a pull request adds `aws-lc-rs` to any workspace crate
- **THEN** `cargo deny check bans` SHALL fail

### Requirement: Truthful Conformance Claims
Documents, code comments and program output SHALL name a cryptographic standard as implemented only when the required tests for it pass. They SHALL NOT use "FIPS validated", "CNSA compliant" or similar words without the matching certificate or customer acceptance.

#### Scenario: Claim without evidence
- **WHEN** a document says that a primitive or protection is implemented
- **AND** no blocking test or running code path supports it
- **THEN** the statement SHALL be corrected before the next release

#### Scenario: Allowed wording
- **WHEN** the vectors for ML-KEM or ML-DSA pass and no certificate exists
- **THEN** the documents MAY say that the standard is implemented and that the NIST sample vectors pass
- **AND** they SHALL name the random generator and entropy sources as an exception until the generator passes its own vectors, and the entropy sources as not validated after that
