# Spec Delta

## MODIFIED Requirements

### Requirement: Bearer-token lifecycle

By default, the kernel SHALL issue an opaque random 16-byte token on `auth/login` and SHALL store the session in the kernel session table. The token SHALL be the only credential needed for subsequent admin requests during its lifetime. Tokens SHALL expire after the per-role idle window from `auth-roles`. Each authenticated request SHALL reset the idle clock (sliding TTL). Once a request has entered the kernel and started executing, its token SHALL be considered live for the duration of that call (no mid-call expiry).

The cargo features `mgmt-token-mldsa` (signed JWT-style with ML-DSA-65) and `mgmt-token-ed25519-legacy` (signed JWT-style with Ed25519) SHALL be available as opt-in alternatives. When `mgmt-token-ed25519-legacy` is disabled at compile time, the legacy Ed25519 management-token issuance and verification implementation SHALL NOT be linked into the production binary, and legacy Ed25519 management tokens SHALL NOT be accepted. This exclusion SHALL NOT prohibit Ed25519 primitives independently required for TLS certificate authentication, and enabling certificate authentication SHALL NOT implicitly enable the legacy-token feature or token acceptance. A bearer token SHALL remain subject to the authenticated transport peer-binding requirement; certificate identity alone SHALL NOT grant an account role.

A `smallaios/admin/heartbeat` verb SHALL accept any valid token and SHALL reset the idle clock without performing any other action.

An optional two-tier (access + refresh) mode SHALL be available via `mgmt/policy.toml` for orchestration-class clients. The access token SHALL have a short configurable TTL; the refresh token SHALL have a longer configurable TTL and SHALL only be acceptable on `smallaios/admin/refresh`.

#### Scenario: Sliding TTL refreshes on use
- **WHEN** a Root client sends an admin request 14 minutes into a 15-minute window
- **THEN** the session idle timer SHALL reset to zero
- **AND** the session SHALL remain valid

#### Scenario: Heartbeat refreshes idle clock
- **WHEN** a UI sends `smallaios/admin/heartbeat` with a valid token
- **THEN** the response SHALL be `{ "ok": true, "payload": { "expires_in": <seconds> } }`
- **AND** the idle clock SHALL be reset

#### Scenario: Long-running call survives expiry mid-flight
- **WHEN** a client invokes a verb that takes 5 seconds and the token would idle-expire 1 second into the call
- **THEN** the call SHALL complete successfully
- **AND** the response SHALL be returned before the session is invalidated

#### Scenario: Ed25519 legacy excluded at compile time
- **WHEN** the binary is built without `mgmt-token-ed25519-legacy`
- **THEN** the legacy Ed25519 management-token issuance and verification implementation SHALL be absent
- **AND** legacy Ed25519 management tokens SHALL be rejected even when Ed25519 TLS certificate authentication is enabled

#### Scenario: TLS certificate support does not enable legacy tokens
- **WHEN** the binary enables hardened Ed25519 TLS certificate authentication without `mgmt-token-ed25519-legacy`
- **THEN** a valid mutually authenticated peer SHALL be able to log in using the default opaque-token flow
- **AND** TLS certificate signing or verification SHALL NOT enable legacy management-token issuance or acceptance
- **AND** subsequent requests SHALL still require the matching authenticated peer and authorized account session
