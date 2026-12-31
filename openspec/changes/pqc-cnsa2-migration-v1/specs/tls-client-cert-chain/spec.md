# Spec Delta

## ADDED Requirements

### Requirement: ML-DSA certificates
The certificate parser and chain verifier SHALL accept ML-DSA-65 and ML-DSA-87 public keys and signatures encoded as RFC 9881 defines. They SHALL refuse HashML-DSA identifiers, algorithm parameters where none are allowed, and keys or signatures of the wrong length.

#### Scenario: Chain signed with ML-DSA-87
- **WHEN** a server presents a chain whose certificates are signed with ML-DSA-87 up to a root in the trust store
- **THEN** the verifier SHALL accept the chain if all other checks pass

#### Scenario: HashML-DSA refused
- **WHEN** a certificate names a HashML-DSA algorithm
- **THEN** the parser SHALL return `TlsClientError::BadCertificate`

#### Scenario: Large certificate chain
- **WHEN** a chain of three ML-DSA-87 certificates is received in several TLS records
- **THEN** the client SHALL process it within its documented memory limit
