# Spec Delta

## ADDED Requirements

### Requirement: Corpus for the Larger Sets, LMS and the Generator
ML-KEM-1024, ML-DSA-87, LMS verification and HMAC_DRBG SHALL meet "Crypto Primitives Replay an Official Test Corpus" from the change that adds each of them.

#### Scenario: Later primitives carry their corpus in-tree
- **WHEN** a reviewer inspects `security/src/` after ML-KEM-1024, ML-DSA-87, LMS verification or HMAC_DRBG was added
- **THEN** each one present SHALL have vector-replay tests from its defining standard or an official corpus
