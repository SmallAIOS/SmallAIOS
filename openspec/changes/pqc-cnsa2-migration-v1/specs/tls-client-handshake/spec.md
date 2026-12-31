# Spec Delta

## ADDED Requirements

### Requirement: PQC-hybrid key exchange by default

The ClientHello SHALL advertise `X25519MLKEM768` (group 0x11EC) as its first group and key share. With `tls.require_pqc = false` (default) it SHALL also offer `x25519`, and SHALL append an audit record when the server selects it. When `tls.require_pqc = true` is configured, the client SHALL refuse a ServerHello that replies with any non-hybrid group, surfacing `TlsClientError::PqcDowngrade`.

#### Scenario: Default offers hybrid first
- **WHEN** the operator config has `tls.require_pqc = false`
- **THEN** the ClientHello's primary `key_share` SHALL be `X25519MLKEM768` (group 0x11EC)
- **AND** `x25519` (group 0x001D) SHALL be offered after it

#### Scenario: Fallback is recorded
- **WHEN** `tls.require_pqc = false` AND the ServerHello selects `x25519`
- **THEN** the handshake SHALL continue
- **AND** an audit record `tls_classical_key_exchange` naming the endpoint SHALL be appended

#### Scenario: Server of different origin
- **WHEN** the server is a standard TLS 1.3 implementation that supports `X25519MLKEM768`
- **THEN** the handshake SHALL complete with that group

#### Scenario: Invalid key share from the server
- **WHEN** the server's ML-KEM ciphertext has the wrong length, or the X25519 result is all zero
- **THEN** the client SHALL emit `TlsClientError::KeyExchange` and terminate the connection

#### Scenario: Hybrid required and server picks classical → reject
- **WHEN** `tls.require_pqc = true` AND the ServerHello selects `x25519` instead of the hybrid group
- **THEN** the client SHALL emit `TlsClientError::PqcDowngrade`
- **AND** the connection SHALL be terminated before deriving handshake-traffic keys

### Requirement: HelloRetryRequest
The client SHALL handle one HelloRetryRequest that selects a group it offered and for which it sent no key share, or that only carries a cookie. It SHALL return the cookie, and SHALL compute the transcript hash as TLS 1.3 defines for a retry. When `x25519` is requested, it SHALL create a new X25519 key and SHALL NOT reuse the X25519 part of the hybrid share. With `tls.require_pqc = true` or the profile `cnsa2`, a request for another group SHALL be refused as a downgrade.

#### Scenario: Classical-only server
- **WHEN** the server answers the hybrid share with a HelloRetryRequest for `x25519` AND `tls.require_pqc = false`
- **THEN** the handshake SHALL complete with `x25519`
- **AND** the audit record `tls_classical_key_exchange` SHALL be appended

#### Scenario: Second request
- **WHEN** the server sends a second HelloRetryRequest
- **THEN** the client SHALL terminate the connection

#### Scenario: Request that changes nothing or was not offered
- **WHEN** the HelloRetryRequest selects a group that was not offered, or one for which a share was already sent
- **THEN** the client SHALL send an `illegal_parameter` alert and terminate the connection

#### Scenario: ServerHello contradicts the retry
- **WHEN** the ServerHello after a retry selects another suite or group than the HelloRetryRequest did
- **THEN** the client SHALL send an `illegal_parameter` alert and terminate the connection

#### Scenario: Retry when hybrid is required
- **WHEN** `tls.require_pqc = true` AND the server requests `x25519`
- **THEN** the client SHALL emit `TlsClientError::PqcDowngrade`

### Requirement: CNSA 2.0 connection profile
When `tls.profile = "cnsa2"` is configured, the client SHALL offer and accept only the group `MLKEM1024`, the suite `TLS_AES_256_GCM_SHA384` and the signature scheme `mldsa87`. The profile SHALL NOT fall back to any other choice, and SHALL NOT use early data or PSK-only handshakes. Until the client also checks certificate status (CRL or OCSP), documents and program output SHALL describe the profile as "CNSA 2.0 algorithms only" and SHALL NOT call it the CNSA TLS profile.

#### Scenario: Matching server
- **WHEN** the profile is `cnsa2` and the server supports all three choices
- **THEN** the handshake SHALL complete with exactly those choices

#### Scenario: Server selects something else
- **WHEN** the profile is `cnsa2` and the server selects another group, suite or signature scheme
- **THEN** the client SHALL terminate the connection before it sends application data

#### Scenario: Wrong certificate type
- **WHEN** the profile is `cnsa2` and any certificate the client has to check is signed with something other than ML-DSA-87
- **THEN** the client SHALL emit `TlsClientError::BadCertificate`

### Requirement: Alert for a failed ML-KEM check
The client SHALL send an `illegal_parameter` alert when a check that FIPS 203 requires fails on data from the server.

#### Scenario: Malformed ML-KEM ciphertext
- **WHEN** the server's ciphertext has the wrong length
- **THEN** the client SHALL send an `illegal_parameter` alert and terminate the connection

## MODIFIED Requirements

### Requirement: Cipher-suite preference list

With the default profile, the ClientHello SHALL advertise exactly two cipher suites, in this order: `TLS_AES_256_GCM_SHA384`, `TLS_CHACHA20_POLY1305_SHA256`. (AES-128-GCM-SHA256 is deferred to a follow-on change per design.md D2.) The client SHALL accept either of the two as the server's selection; selection of any other suite SHALL be rejected with `TlsClientError::BadHandshake`. With `tls.profile = "cnsa2"`, the ClientHello SHALL advertise only `TLS_AES_256_GCM_SHA384`.

#### Scenario: Server selects unsupported suite → reject
- **WHEN** the ServerHello selects `TLS_AES_128_GCM_SHA256` (not advertised)
- **THEN** the client SHALL return `TlsClientError::BadHandshake`

#### Scenario: CNSA 2.0 profile offers one suite
- **WHEN** the profile is `cnsa2`
- **THEN** the ClientHello SHALL list `TLS_AES_256_GCM_SHA384` and no other suite

### Requirement: CertificateVerify signature-suite allow-list

The client SHALL accept CertificateVerify signatures only from this allow-list: `mldsa87`, `mldsa65` (both with an empty context), `ed25519`, `ecdsa_secp256r1_sha256`, `rsa_pss_rsae_sha256` (when the signing key is RSA ≥ 3072 bits), `rsa_pss_rsae_sha384`, `rsa_pss_rsae_sha512`. Any other algorithm — including `rsa_pkcs1_sha1`, `ecdsa_sha1`, `dsa_sha1`, or any SHA-1-based suite — SHALL be rejected with `TlsClientError::BadCertificate`.

#### Scenario: SHA-1 signature refused
- **WHEN** the CertificateVerify uses `rsa_pkcs1_sha1`
- **THEN** the client SHALL emit `TlsClientError::BadCertificate`

#### Scenario: Short RSA key refused
- **WHEN** the CertificateVerify is `rsa_pss_rsae_sha256` and the RSA key has 2048 bits
- **THEN** the client SHALL emit `TlsClientError::BadCertificate`

#### Scenario: ML-DSA signature accepted
- **WHEN** the CertificateVerify is `mldsa87` or `mldsa65` with a valid signature over the transcript
- **THEN** the client SHALL accept it

#### Scenario: Ed25519 signature accepted
- **WHEN** the CertificateVerify is `ed25519` with a valid signature over the transcript
- **THEN** the client SHALL accept it

## REMOVED Requirements

### Requirement: PQC-hybrid key exchange behind operator opt-in
**Reason**: The default changes from classical to hybrid key exchange, so the old default no longer holds.

**Migration**: See "PQC-hybrid key exchange by default". `tls.require_pqc = true` keeps its meaning; with `false` the client now offers the hybrid group first and still accepts `x25519`.
