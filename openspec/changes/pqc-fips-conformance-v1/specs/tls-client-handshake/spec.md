# Spec Delta

## ADDED Requirements

### Requirement: Hybrid Key Exchange Works with Other Implementations
With `tls.require_pqc = true` the client SHALL complete a TLS 1.3 handshake with an implementation of different origin that supports `X25519MLKEM768`.

#### Scenario: Independent server with hybrid required
- **WHEN** `tls.require_pqc = true` AND the server is a standard TLS 1.3 implementation that supports `X25519MLKEM768`
- **THEN** the handshake SHALL complete with that group
- **AND** application data SHALL arrive unchanged in both directions
