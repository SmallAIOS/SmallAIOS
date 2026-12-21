# Spec Delta

## ADDED Requirements

### Requirement: Independently interoperable external Zenoh profile

External management telemetry SHALL use a documented Zenoh wire profile whose
protocol version, supported operations and resource limits are explicit. The
profile SHALL support the existing management publications and request/reply
keyspaces without treating a private, Zenoh-inspired frame format as compatible.
Qualification SHALL demonstrate communication with independently pinned upstream
router and subscriber tools, with their versions and immutable provenance
recorded. In-process delivery or a local capturing sink alone SHALL NOT satisfy
external interoperability acceptance.

#### Scenario: External subscriber receives a real publication

- **WHEN** a subscriber attached through the pinned external router subscribes to `smallaios/metrics/audit_fingerprint`
- **AND** the management session is explicitly enabled, authenticated and ready, with a healthy transport through the next eligible publication opportunity
- **AND** an authenticated management action appends a real local audit record
- **THEN** the subscriber SHALL receive a JSON publication containing the resulting local chain head and record count
- **AND** the evidence SHALL identify the independently pinned router/subscriber and supported wire profile

#### Scenario: Unsupported profile fails explicitly

- **WHEN** a peer requires a protocol version or mandatory operation outside the supported profile
- **THEN** the session SHALL fail with a bounded, non-secret compatibility diagnostic
- **AND** it SHALL NOT silently switch to a private frame format or report a usable session

#### Scenario: Authenticated external admin request and reply

- **WHEN** an external client connects using the supported profile to an enabled, ready management session
- **AND** its originating TLS certificate or PSK identity is authenticated and it successfully logs in through `smallaios/admin/login`
- **AND** it sends `smallaios/admin/whoami` with its valid, unexpired token from the same authenticated originating peer
- **THEN** it SHALL receive a successful JSON reply identifying its actual session user and role
- **AND** an otherwise valid replay from a different authenticated peer SHALL be rejected under the existing peer-mismatch policy
- **AND** merely advertising queryables that reject all valid authenticated requests SHALL NOT satisfy interoperability acceptance

### Requirement: Authenticated external management transport

External management sessions SHALL enforce the existing TLS 1.3, hybrid
X25519+ML-KEM-768 and AES-256-GCM requirements using the shared configured trust
policy. They SHALL authenticate the configured peer and bind management request
identity to authenticated transport evidence. A router connection SHALL NOT be
treated as proof of every downstream client's identity. There SHALL be no
plaintext, untrusted-peer or weaker-cryptography fallback on connection failure.
Failure to meet these requirements SHALL prevent management session readiness.

#### Scenario: Invalid trust prevents publication

- **WHEN** an endpoint presents an untrusted certificate or a certificate for a different configured peer
- **THEN** the session SHALL reject the peer before transmitting management payloads
- **AND** local status SHALL expose a sanitized trust failure without credentials or raw peer-supplied diagnostic text

#### Scenario: Required cryptography cannot be negotiated

- **WHEN** a peer cannot negotiate the required TLS version, hybrid key exchange or cipher
- **THEN** the management connection SHALL fail closed
- **AND** no retry SHALL relax the configured cryptographic policy

#### Scenario: Routed requests lack authenticated origin identity

- **WHEN** a routed admin request does not carry transport-authenticated evidence sufficient to bind its originating peer to the login session
- **THEN** the request SHALL NOT be dispatched as an authenticated admin operation
- **AND** the router's own identity SHALL NOT be substituted for the missing originating peer identity

### Requirement: Bounded external framing and connection work

The supported external profile SHALL define finite bounds for encoded and decoded
frames, retained partial input, concurrent requests and connection/handshake
deadlines. Declared sizes SHALL be checked before allocation or buffering beyond
those bounds. Oversized, malformed or incomplete traffic SHALL NOT cause
unbounded memory use, indefinite waits or disruption of the local audit producer.

#### Scenario: Oversized incoming frame

- **WHEN** a peer declares a frame larger than the supported frame limit
- **THEN** the session SHALL reject it before retaining or allocating its declared body
- **AND** the failure SHALL be observable without logging the frame contents

#### Scenario: Peer stalls during connection or a partial frame

- **WHEN** the configured deadline expires before connection setup or an incoming frame completes
- **THEN** the session SHALL terminate the incomplete exchange and release its retained resources
- **AND** any reconnect SHALL follow the bounded retry policy

### Requirement: Hardened management certificate authentication

The v1 shared management transport SHALL support Ed25519 certificate identities
and require mutual TLS on direct admin connections. Peer certificates SHALL be
validated for their client or server purpose, configured trust, validity period,
key usage and certificate constraints; server identities SHALL additionally match
the configured DNS name or IP address. Missing client credentials, invalid proof
of private-key possession, invalid handshake completion, unsupported critical
extensions and malformed or ambiguous certificates SHALL be rejected before an
admin identity or application request is accepted. Private keys SHALL match their
configured certificates. Unsupported credential modes SHALL fail explicitly.

Before enabling production private-key use, Ed25519 signing and key derivation
SHALL be hardened against secret-dependent control flow and memory access, and
secret material SHALL have bounded lifetimes with explicit cleanup on success,
failure and cancellation. Credential files SHALL have restrictive ownership and
permissions, and credentials SHALL NOT appear in configuration output, audit
payloads or diagnostics. TLS certificate support SHALL NOT enable legacy signed
management tokens. Hybrid X25519+ML-KEM-768 key exchange and AES-256-GCM SHALL
remain mandatory; Ed25519 certificate authentication SHALL NOT be described as
post-quantum authentication.

#### Scenario: Missing or invalid direct-admin client authentication

- **WHEN** a direct client omits its certificate, supplies a certificate for the wrong purpose, or fails its certificate proof or Finished verification
- **THEN** the server SHALL reject the connection without creating an authenticated admin identity
- **AND** no account login or bearer-token request from that connection SHALL be dispatched

#### Scenario: Credentials rejected before activation

- **WHEN** enabled configuration selects an unsafe private-key file, a mismatched key and certificate, or an unsupported credential encoding or mode
- **THEN** activation SHALL fail with a sanitized credential error
- **AND** the transport SHALL NOT fall back to anonymous, plaintext or weaker authentication

#### Scenario: Hardened signer qualification gate

- **WHEN** a release enables Ed25519 management mutual TLS
- **THEN** qualification SHALL include standard signature vectors, negative certificate/handshake tests, secret-dependent execution review and secret-lifetime cleanup tests
- **AND** passing an interoperability handshake alone SHALL NOT satisfy the private-key hardening gate

#### Scenario: Cancelled handshake releases secret material

- **WHEN** a handshake fails, is cancelled or reaches its deadline
- **THEN** ephemeral and temporary private-key material SHALL be cleared when its owner is released
- **AND** no failed-handshake identity SHALL become visible to the management dispatcher
