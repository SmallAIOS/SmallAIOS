# security Specification

## Purpose
Defines the password hashing (Argon2id) and one-time code (TOTP) functions for
login, and points to `kernel-security` as the one place that describes
speculative-execution protections. The container console uses only the password
hashing and refuses accounts that require a one-time code; the SIMD versions of
Argon2id do not exist yet.

## Requirements
### Requirement: Argon2id KDF
The `security` crate SHALL provide an Argon2id KDF as a `#![no_std]` clean-room Rust implementation in `security/src/argon2id.rs`. The implementation SHALL conform to RFC 9106 and SHALL be tested against the RFC 9106 KAT vectors. The external `argon2` crate MAY appear in `dev-dependencies` only as a validation oracle; it SHALL NOT enter the production dependency graph.

#### Scenario: RFC 9106 vector matches
- **WHEN** `argon2id_hash` is called with the RFC 9106 test vector inputs
- **THEN** the returned tag SHALL equal the RFC 9106 expected output

### Requirement: Argon2id SIMD shims
Per-arch SIMD shims for the Argon2id KDF (NEON for AArch64, AVX2 for x86-64) SHALL be available behind cargo features and SHALL fall back to the portable path when not enabled.

#### Scenario: SIMD shim matches portable path
- **WHEN** the same input is hashed with and without the SIMD feature
- **THEN** the resulting tags SHALL be byte-identical

### Requirement: Argon2id API
The `security` crate SHALL expose:

```rust
pub fn argon2id_hash(
    password: &[u8],
    salt: &[u8],
    params: Argon2idParams,
) -> [u8; 32];

pub fn argon2id_verify(
    password: &[u8],
    phc_string: &str,
) -> Result<bool, Error>;

pub fn argon2id_format_phc(
    salt: &[u8],
    tag: &[u8; 32],
    params: Argon2idParams,
) -> heapless::String<256>;

pub struct Argon2idParams { pub m_cost_kib: u32, pub t_cost: u32, pub p_cost: u32 }
```

#### Scenario: PHC round-trip
- **WHEN** a hash is formatted to PHC and re-parsed via `argon2id_verify`
- **THEN** verification with the original password SHALL succeed
- **AND** verification with a different password SHALL fail

### Requirement: TOTP (RFC 6238) module
The `security` crate SHALL provide an RFC 6238 TOTP module supporting the standard SHA-1 HMAC variant for interoperability with common authenticator apps. The implementation SHALL be `#![no_std]` and SHALL be tested against the RFC 6238 test vectors. The module SHALL expose:

```rust
pub fn totp_generate(
    secret: &[u8],
    unix_time: u64,
    digits: u32,    // typically 6
    period: u32,    // typically 30 seconds
) -> u32;

pub fn totp_verify(
    secret: &[u8],
    code: u32,
    unix_time: u64,
    digits: u32,
    period: u32,
    window: u32,    // accepted clock-skew steps
) -> bool;
```

A SHA-3-based variant MAY be added in a future change without breaking the SHA-1 path.

#### Scenario: RFC 6238 vector matches
- **WHEN** `totp_generate` is called with the RFC 6238 reference key and timestamp 59
- **THEN** the result SHALL equal the documented RFC 6238 6-digit output

#### Scenario: Clock-skew tolerance
- **WHEN** a code generated for time t is verified at time t+25 (within a 30-s period and window=1)
- **THEN** verification SHALL succeed

#### Scenario: Out-of-window code rejected
- **WHEN** a code generated for time t is verified at time t+90 (window=1)
- **THEN** verification SHALL fail

### Requirement: Speculative-execution mitigations cross-reference

The `security` capability SHALL cross-reference the `kernel-security` speculative-execution mitigation matrix so that a reviewer auditing the security posture finds a single canonical pointer rather than scattered per-arch detail.

#### Scenario: Security review locates the speculation mitigations

- **GIVEN** a reviewer auditing the SmallAIOS security posture
- **WHEN** they look for speculative-execution side-channel coverage
- **THEN** the `security` spec SHALL point to the `kernel-security` capability and `docs/spec-exec-audit.md` as the authoritative source
- **AND** the cross-reference SHALL note that the constant-time cryptographic discipline (`pqc-crypto`) is a *separate* concern tracked independently — speculative-execution mitigations do not subsume side-channel-resistant crypto and vice versa

#### Scenario: Mitigation opt-outs are documented with their residual risk

- **GIVEN** a deployment that enables a performance opt-out (e.g. `spec-exec-ibpb-off`)
- **WHEN** the security posture is assessed
- **THEN** the residual Spectre v2 risk accepted by that opt-out SHALL be documented in `docs/spec-exec-audit.md`
- **AND** the `security` spec SHALL require that any such opt-out be an explicit, non-default Cargo feature

