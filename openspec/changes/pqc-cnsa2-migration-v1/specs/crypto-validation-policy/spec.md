# Spec Delta

## ADDED Requirements

### Requirement: Ban List Follows New Binding Crates
The ban list in `deny.toml` SHALL also name `aws-lc-rs`, `aws-lc-sys`, `aws-lc-fips-sys`, `wolfssl-wolfcrypt`, `wolfcrypt`, `wolfcrypt-rs`, `mlkem-native`, `pqcrypto-kyber` and `pqcrypto-dilithium`, and SHALL be extended when a further C or C++ crypto binding becomes known.

#### Scenario: Newer binding crate added
- **WHEN** a pull request adds `aws-lc-rs` to any workspace crate
- **THEN** `cargo deny check bans` SHALL fail

### Requirement: Independent Check of Self-Written Primitives
Every public-key primitive written in this project SHALL also be checked against at least one implementation of different origin. That implementation SHALL NOT be linked into any product build.

#### Scenario: Round trips alone are not evidence
- **WHEN** the only tests of a public-key primitive use this project's code on both sides
- **THEN** the primitive SHALL be treated as unvalidated

#### Scenario: Oracle stays out of the product
- **WHEN** the dependency tree of any product crate is listed without development dependencies
- **THEN** no oracle crate SHALL appear in it

#### Scenario: Oracle disagrees
- **WHEN** this project's code and an oracle give different results for the same input
- **THEN** the test SHALL fail and SHALL print the input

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

## MODIFIED Requirements

### Requirement: Crypto Primitives Replay an Official Test Corpus

Every cryptographic primitive in the `security` crate SHALL be
validated by replaying an official public test corpus —
Wycheproof/C2SP, NIST CAVP/ACVP, or the test vectors of the defining
RFC/FIPS document — as part of the crate's standard `cargo test` run.
The corpus SHALL be checked into the repository (generated modules or
fixture files), every vector SHALL be executed (no sampling), and a
failing vector SHALL identify itself (test-case id or vector index)
in the failure output. New primitive changes SHALL name their corpus
in the change proposal before implementation starts.

#### Scenario: Existing primitives carry their corpus in-tree

- **WHEN** a reviewer inspects `security/src/` for the shipped
  primitives (SHA-2/SHA-3, ChaCha20-Poly1305, AES-256-GCM, Ed25519,
  X25519, ML-KEM-768, ML-KEM-1024, ML-DSA-65, ML-DSA-87, LMS
  verification, HMAC_DRBG)
- **THEN** each SHALL have vector-replay tests sourced from its
  defining standard or an official corpus
- **AND** the vectors SHALL execute in `cargo test -p smallaios-security`
  without network access

#### Scenario: Every parameter set and every rejection case

- **WHEN** a primitive has more than one parameter set, or its corpus
  contains inputs that must be refused
- **THEN** the vectors of each shipped parameter set SHALL be replayed
- **AND** the "must be refused" vectors SHALL be replayed as well
- **AND** a vector that the interface cannot express SHALL be counted
  and listed with the reason, not dropped silently

#### Scenario: Corpus origin can be checked

- **WHEN** a corpus file is checked in
- **THEN** its source, version, licence notice and SHA-256 hash SHALL be
  recorded beside it
- **AND** a converted corpus SHALL be reproducible from the original
  with a script in the repository

#### Scenario: A new primitive without a named corpus is rejected in review

- **WHEN** a change proposal adds a crypto primitive to `security/`
  without naming the official corpus it will replay
- **THEN** the proposal SHALL be considered incomplete against this
  policy
- **AND** the corpus SHALL be named before implementation tasks begin

#### Scenario: Corpus failure output identifies the vector

- **WHEN** any replayed vector produces the wrong outcome
- **THEN** the test failure output SHALL include the corpus's
  identifier for that vector (e.g. Wycheproof `tc_id`, CAVP case
  number)
