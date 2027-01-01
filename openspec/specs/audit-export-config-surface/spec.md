# audit-export-config-surface Specification

## Purpose

Defines the exporter's configuration file, token keyfile and saved-state file, and the role-gated console commands and startup rules that control export.

## Requirements

### Requirement: `/data/audit_export/immudb.toml` schema

The exporter SHALL read its configuration from `/data/audit_export/immudb.toml`. The file SHALL conform to the following schema (defaults shown):

```toml
[exporter]
enabled            = false
endpoint           = ""                         # required when enabled
fallback_endpoints = []                         # optional rotation list
auth_mode          = "bearer"                   # "bearer" (v1) or "mtls" (v2)
token_path         = "/data/audit_export/immudb.token"
state_path         = "/data/audit_export/last_state.bin"
database           = "smallaios_audit"
batch_size         = 100
batch_interval_ms  = 1000
buffer_bytes       = 4194304
backoff_initial_ms = 10000
backoff_cap_ms     = 300000

[tls]
require_pqc        = false
server_pubkey_fingerprint = ""                  # SHA-256 of TLS trust-anchor certificate DER
trust_store_path = ""                           # PEM trust-anchor bundle

[verification]
state_signing_pubkey_fingerprint = ""           # SHA-256 of uncompressed P-256 SEC1 key

[record_filter]
include_actions = []
exclude_actions = [
  "audit_export_attempt",
  "audit_export_overflow",
  "audit_export_proof_failure",
  "audit_export_rollback_suspected",
  "audit_export_decode_failure",
  "audit_export_state_init",
  "immudb_state",
]
```

The schema SHALL be additive: future fields appended; existing fields never renamed or repurposed.

#### Scenario: Default config disables exporter
- **WHEN** no `immudb.toml` exists
- **THEN** the exporter SHALL use the defaults above, with `enabled = false` and `endpoint = ""`
- **AND** startup SHALL NOT create the file; the first accepted Root change writes the complete schema
- **AND** no network traffic SHALL be issued

#### Scenario: Enabled without endpoint refuses to start
- **WHEN** Root sets `exporter.enabled` to `true` while `endpoint` is empty
- **THEN** the validator SHALL refuse the write before the file is replaced
- **AND** the previous value of `enabled` SHALL remain in effect

#### Scenario: Live reload of batch_size
- **WHEN** Root writes `exporter.batch_size` to 500 in the management console while that console's exporter is running
- **THEN** that exporter's subsequent batches SHALL respect the new size without restart

#### Scenario: Capacity changes require disabling first
- **WHEN** `buffer_bytes` is changed while the exporter is enabled
- **THEN** the write SHALL be rejected before persistence or activation
- **AND** the operator SHALL disable export before changing capacity
- **AND** disabling SHALL discard pending export records only after detaching
  the tap and stopping further dispatch; their local audit log SHALL remain
- **AND** an already-issued operation MAY finish before shutdown completes
- **AND** batch size, interval and backoff SHALL remain live-reloadable

#### Scenario: Disabled startup reads configuration only
- **WHEN** startup reads a missing or disabled `immudb.toml`
- **THEN** it MAY perform one bounded configuration read and parse
- **AND** it SHALL NOT create an exporter queue, tap, worker or timer
- **AND** it SHALL NOT open token, saved state, trust or host-identity files
- **AND** it SHALL NOT open an exporter network connection

### Requirement: Separate TLS and state-signing pins

The TLS pin retains the certificate-anchor meaning established by `tls-tcp-client-v1`. The state-signing pin is a separate, mandatory 64-hex-character SHA-256 fingerprint when enabled; it MUST NOT default to the TLS pin or to a key received from the server. Both pins default to empty when disabled.

#### Scenario: Missing state-signing pin refuses enabled configuration
- **WHEN** `enabled = true` has a valid TLS pin and trust store but no state-signing pin
- **THEN** configuration validation SHALL fail before opening a socket
- **AND** the operator SHALL be required to supply the independently authenticated signing-key fingerprint

### Requirement: Token keyfile at `/data/audit_export/immudb.token`

The bearer-mode authentication token SHALL be stored at `/data/audit_export/immudb.token` with mode 0600 and owned by kernel. The file SHALL contain exactly the token bytes (no leading or trailing whitespace, no newline, no PEM framing). The loader SHALL refuse to read the file if its mode is laxer than 0600.

The TOML file (`immudb.toml`) SHALL NOT contain the token itself; it SHALL only reference `token_path`.

#### Scenario: Mode 0644 token rejected
- **WHEN** `/data/audit_export/immudb.token` exists with mode 0644
- **THEN** the loader SHALL refuse to read it
- **AND** the exporter SHALL refuse to start
- **AND** an audit record `audit_export_attempt code = -EACCES` SHALL be appended

### Requirement: Token contents stay out of commands and audit records

No management command SHALL accept, print, write or record token contents, and `audit-export status` SHALL NOT read the token file. Only the exporter's keyfile loader SHALL read it. The operator replaces the token file directly on the data volume, and the replacement itself SHALL NOT append an audit record. A `config_write` record for `exporter.token_path` contains the old and new path strings.

#### Scenario: Token rotation leaves no token in the audit log
- **WHEN** an operator replaces the token file on the data volume
- **THEN** no audit record SHALL contain the old or new token
- **AND** no `config_write` record SHALL be appended for the replacement

### Requirement: Role gate for exporter configuration

`Role::Root` SHALL be the only role permitted to write `immudb.toml` through the management surface; every role MAY read the secret-free status, which includes the endpoint. No role SHALL be able to read or write the contents of `immudb.token` through it; that file is protected by its 0600 mode and process ownership. The management shell SHALL expose `audit-export status` (any role; shows endpoint plus last result) and `audit-export config` (Root only; mutates `immudb.toml`).

#### Scenario: Operator config write denied
- **WHEN** `Role::Operator` issues `audit-export config exporter.endpoint 'https://immudb.example.com:3322'`
- **THEN** the console SHALL print a permission refusal and leave `immudb.toml` unchanged
- **AND** an audit `DENY:audit_export_config` record with `code = -EPERM` SHALL be appended

#### Scenario: Viewer reads endpoint
- **WHEN** `Role::Viewer` issues `audit-export status`
- **THEN** the output SHALL show the configured endpoint and the last batch result
- **AND** SHALL NOT include the token bytes or its path's contents

### Requirement: Authenticated container management-console entry point

The container SHALL provide an explicit `--management-console` mode when
compiled with `audit-export`, using the existing console-login and live
session machinery. HTTP/inference routes and health-check behavior SHALL remain
unchanged. Normal startup MAY activate the explicitly enabled exporter as
specified below; health-check mode SHALL bypass all exporter setup.
It SHALL require a local TTY, protect password input, enforce login lockout,
session expiry and required password changes, and restore terminal settings.
No command SHALL obtain authority from a caller-supplied role string.
Console audit records SHALL identify the actor as
`<role>:<user>@tty/session:<id>`.

The console and an enabled HTTP container SHALL NOT own the same local audit
log at the same time: each takes an exclusive non-blocking lock for its
lifetime, and the second SHALL refuse to start with a message naming the log.
Status and live reload apply to the exporter running in the console process; a
running HTTP container applies configuration changes only after a restart.

#### Scenario: Container console session identity
- **WHEN** Operator `alice` logs in to the container management console as session 3
- **THEN** the `auth_login` record SHALL contain `who: "operator:alice@tty/session:3"` and `surface: "tty"`

#### Scenario: Console refused while the service owns the log
- **WHEN** an enabled HTTP container is running and `--management-console` starts on the same data volume
- **THEN** the console SHALL exit before login without changing configuration

#### Scenario: Authenticated status and Root-only configuration
- **WHEN** an authenticated live session invokes an audit-export command
- **THEN** every role MAY read secret-free status
- **AND** only Root SHALL mutate configuration through ConfigSurface
- **AND** denied mutation SHALL append `DENY:audit_export_config` locally

#### Scenario: Change too large to audit
- **WHEN** the audit record of a Root configuration change would exceed the local ring's record size limit
- **THEN** the change SHALL be refused before the configuration file is replaced
- **AND** the console SHALL remain usable

#### Scenario: Expired or password-change-required session
- **WHEN** the session is stale, expired, or requires a password change
- **THEN** the console SHALL deny audit-export command dispatch
- **AND** require login or completion of the password-change flow

### Requirement: Explicitly enabled normal container startup

Normal container startup SHALL start export only when both the `audit-export`
build feature and validated TOML `enabled = true` are present. Local credential,
saved-state and trust-storage preflight SHALL precede worker creation and remote
connections. Invalid local startup configuration or audit storage SHALL refuse
normal container startup before HTTP binds. The authenticated console SHALL
remain available to repair a refused exporter activation.

#### Scenario: Unsafe local setup refuses normal startup
- **WHEN** enabled export has an unsafe credential file, invalid saved anchor,
  malformed trust bundle or unusable local audit storage
- **THEN** normal container startup SHALL fail before HTTP/inference service
- **AND** no exporter request SHALL be sent
- **AND** errors SHALL NOT disclose credentials

#### Scenario: State path collides with the configuration file
- **WHEN** `state_path`, or its `.tmp` or `.lock` sibling, names the configuration file or its `.tmp` stage
- **THEN** exporter activation SHALL be refused before any of these files is created, locked or removed

### Requirement: Remote failures after container startup

Once local setup
succeeds, remote transport and verification failures SHALL follow the existing
retry/halt policy rather than stop inference service.

#### Scenario: Remote outage after valid local setup
- **WHEN** local preflight succeeds but the configured endpoint is unreachable
- **THEN** the exporter SHALL back off while retaining its bounded queue
- **AND** HTTP/inference service SHALL remain available

### Requirement: Atomic-rewrite of exporter state

The state file `/data/audit_export/last_state.bin` SHALL be updated via stage-and-rename: write to `last_state.bin.tmp`, `fsync`, then atomic `rename`. A crash mid-write SHALL leave either the previous valid state or no file at all; the loader SHALL handle the "no file" case as "cold start."

#### Scenario: Crash before rename leaves previous state intact
- **WHEN** the exporter writes `last_state.bin.tmp` and the kernel crashes before rename
- **THEN** on next boot `last_state.bin` SHALL contain the previous (pre-crash) state
- **AND** the orphan `last_state.bin.tmp` SHALL be removed during boot cleanup

#### Scenario: Cold start with no state file proceeds with proveSinceTx = 0
- **WHEN** the exporter starts and `last_state.bin` is absent
- **THEN** the first `VerifiableSet` SHALL use `proveSinceTx: 0`
- **AND** the response SHALL be persisted before any further batch is dispatched
