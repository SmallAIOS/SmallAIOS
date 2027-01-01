## ADDED Requirements

### Requirement: PQC constant-time invariants documented
Every PQC code path in `security/src/crypto/` SHALL document its constant-time invariants in `docs/pqc-side-channel.md`. Non-CT operations SHALL be tagged `// NOT-CT:` with rationale. Equality on secret-derived bytes SHALL use `subtle::ConstantTimeEq`.

#### Scenario: Equality comparison on secret data uses constant-time
- **WHEN** code under `security/src/crypto/` compares byte slices that depend on secret material (decapsulated keys, signatures, MAC tags)
- **THEN** it uses `subtle::ConstantTimeEq::ct_eq`, never `==` or `slice::eq`
