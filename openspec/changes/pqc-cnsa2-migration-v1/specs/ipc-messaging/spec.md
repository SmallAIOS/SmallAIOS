# Spec Delta

## ADDED Requirements

### Requirement: Unfinished TLS refuses connections
Until the IPC system has a complete TLS 1.3 implementation, a request to enable TLS SHALL fail. The IPC system SHALL NOT mark a peer as verified without checking a certificate or key.

#### Scenario: TLS requested but not available
- **WHEN** the configuration enables TLS for the IPC listener and the build has no complete TLS implementation
- **THEN** the listener SHALL NOT start
- **AND** the error SHALL say that TLS is not available

#### Scenario: Unchecked handshake messages
- **WHEN** a peer sends handshake messages without a valid signature
- **THEN** the session SHALL NOT report the peer as verified

## MODIFIED Requirements

### Requirement: TLS 1.3 Transport with PQC
The IPC system SHALL support TLS 1.3 with post-quantum key exchange for encrypted external communication once the build contains a complete TLS server. Until then "Unfinished TLS refuses connections" applies.

#### Scenario: Establish PQC TLS connection
- WHEN the build contains a complete TLS server, TLS is enabled and an external client initiates a connection
- THEN the IPC system MUST perform a TLS 1.3 handshake using hybrid X25519+ML-KEM-768 key exchange
- AND MUST encrypt all subsequent data with AES-256-GCM
- AND MUST reject connections attempting TLS versions below 1.3
