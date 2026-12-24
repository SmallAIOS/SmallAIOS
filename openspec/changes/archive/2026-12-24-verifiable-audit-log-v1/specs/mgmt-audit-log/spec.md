## ADDED Requirements

### Requirement: Exporter-emitted audit record types

The audit ring SHALL accept and serialize the following new `action` verbs emitted by the `audit-export/` exporter:

- `audit_export_attempt` — one record per successful or retryable export or connection attempt; one on an authorization halt (rejected or unusable token), repeated once per minute while that halt lasts; and one when startup refuses unsafe local session resources. `code = 0` on success, otherwise a negative errno. Contains `extra.grpc_status` when the server returned a gRPC error status for that attempt.
- `audit_export_overflow` — emitted at most once per minute, summarizing the count of records dropped from the exporter buffer in the prior interval. Contains an `extra.dropped` integer field.
- `audit_export_proof_failure` — emitted once per halt when proof verification or TLS server authentication fails. Contains `extra.failure_reason` (one of `signature`, `inclusion`, `consistency`, `pubkey_mismatch`) when the failed check is known; a TLS or trust-store failure carries no reason.
- `audit_export_rollback_suspected` — emitted once per halt when the server's `currentState.txId` regresses below the locally stored value, with `extra.local_tx_id` and `extra.remote_tx_id`; or, without those fields, when a rebuilt session does not match the previous session's saved state or freshness floor.
- `audit_export_decode_failure` — emitted once per halt when a server response or the saved state cannot be decoded, the server returns a non-retryable gRPC status, a request cannot be encoded, or a running exporter's session cannot be prepared again. Contains `extra.byte_offset` when the protobuf decoder located the error and `extra.grpc_status` when the server returned a status.
- `audit_export_state_init` — emitted once on cold start when no `last_state.bin` is present. Contains `extra.initial_tx_id` from the server's first `currentState`.
- `immudb_state` — emitted on every successful `VerifiableSet`. Contains `extra.tx_id`, `extra.tx_hash_hex`, `extra.signature_hex`.

All seven verbs SHALL participate in the SHA-3-256 hash chain identically to existing verbs, with `who = "audit-export"`, `surface = kernel` and their metadata in the record's top-level `extra` object. They SHALL NOT be subject to the denial rate limit (they are bounded by the once-per-minute or once-per-event constraints documented above).

#### Scenario: Exporter success appends two records
- **WHEN** a `VerifiableSet` completes successfully
- **THEN** the audit ring SHALL gain one `audit_export_attempt code = 0` record
- **AND** one `immudb_state` record
- **AND** both SHALL appear in the on-disk JSONL within the normal flush window

#### Scenario: Proof failure halts and audits once
- **WHEN** the verifier rejects a server response with an ECDSA-P256 signature mismatch
- **THEN** exactly one `audit_export_proof_failure` record SHALL be appended with `extra.failure_reason = "signature"`
- **AND** no further `audit_export_attempt` records SHALL be emitted until an accepted `audit-export config` write or a process restart starts a new session, which SHALL authenticate the saved state against the server again before any write

#### Scenario: Exporter record identity and metadata
- **WHEN** the audit exporter appends `audit_export_state_init`
- **THEN** the record SHALL contain `who: "audit-export"`, `surface: "kernel"` and a top-level `extra` object holding `initial_tx_id`

### Requirement: Container service audit events

With `audit-export` built and `enabled = true`, the HTTP container SHALL append `container_start` before HTTP binds, `model_load` per discovered model, `container_ready`, one `http_request_summary` per 60 s window for each route and model that served requests, and `container_stop`, each with `who = "kernel"` and `surface = kernel`. It SHALL NOT append per-request records or record bodies, prompts, headers, raw paths, client addresses or unknown model names. Shutdown SHALL also append the partial last window. The probe routes `/healthz`, `/readyz` and `/metrics` SHALL NOT be summarised. Requests matching no route SHALL be counted under `unmatched`, and requests without a model accepted at boot under `-`.

Known limitation: the container's `/data/audit/log.jsonl` is not rotated in this version. "Hybrid rotation with hard failsafe" does not yet apply to it, because rotation must first preserve the cumulative record ordinal and verified chain origin used in export keys.

#### Scenario: Boot inventory audits each model
- **WHEN** an enabled container discovers one servable and one rejected model
- **THEN** it SHALL append `model_load` with `code = 0` for the first and a negative errno for the second, then `container_ready`

#### Scenario: Unusable audit storage refuses startup before bind
- **WHEN** `container_start` cannot be appended and flushed
- **THEN** the container SHALL exit before HTTP binds

#### Scenario: Requests are summarised per window
- **WHEN** a route other than a probe route serves requests for one model during a 60 s window
- **THEN** one `http_request_summary` SHALL be appended for that route and model with its outcome counts
- **AND** a window with no requests SHALL append nothing

#### Scenario: Local append failure stops service auditing without stopping inference
- **WHEN** appending a summary fails
- **THEN** no further HTTP-mode record SHALL be appended in that process
- **AND** inference requests SHALL still be served

#### Scenario: Disabled exporter records nothing in HTTP mode
- **WHEN** `enabled = false` or the `audit-export` feature is absent
- **THEN** no container service record SHALL be appended and no `/data/audit` file SHALL be created

### Requirement: Excluded actions still chain locally

Records carrying any of the seven new actions SHALL participate in the local SHA-3-256 hash chain regardless of whether they appear in `[record_filter] exclude_actions`. Exclusion applies only to the off-box export pipeline; the local chain remains complete and verifiable on-box.

#### Scenario: Excluded record still hashed locally
- **WHEN** `audit_export_attempt` is in `exclude_actions` and one is appended
- **THEN** the record SHALL participate in the local hash chain
- **AND** the next coherent audit fingerprint snapshot SHALL reflect the new chain head
- **AND** the record SHALL NOT be shipped to immudb

## MODIFIED Requirements

### Requirement: Audit record fields
Every audit record SHALL have the fields `{ ts, who, surface, action, before, after, code, prev_hash, hash }`. `ts` is a UNIX nanosecond timestamp. `who` is the user identity (`root`, an Operator name, a Viewer name, or `kernel` for system events), `audit-export` for records written by the audit exporter, or `<role>:<user>@tty/session:<id>` for a session of the container management console. `surface` is one of `tty`, `zenoh`, `toml`, `kernel`. `action` is the verb (`auth_login`, `auth_logout`, `model_load`, `config_write`, `DENY:<syscall>`, `auto_logout`, `firstboot_complete`, etc.). `before` and `after` are JSON values for config writes (null for non-write actions). `code` is the result code (`0` on success, negative POSIX errno on failure).

A record SHALL also carry the additional top-level fields its action defines: `path` for `config_write`, `model` for `model_load`, `count` for `DENY_BURST`, `signature` for a signed `checkpoint`, and a typed `extra` JSON object for actions that define metadata, such as the exporter actions and `http_request_summary`.

#### Scenario: Successful login record
- **WHEN** Root logs in via TTY, outside the container management console, at time t
- **THEN** the audit ring SHALL contain `{ ts: t, who: "root", surface: "tty", action: "auth_login", code: 0, ... }`

#### Scenario: Config write captures before/after
- **WHEN** Root writes `metrics.cpu.interval_ms` from 1000 to 500
- **THEN** the audit record SHALL contain `before: 1000, after: 500`

### Requirement: SHA-3-256 hash chain
Every record SHALL include `prev_hash` (the SHA-3-256 hash of the immediately preceding record's serialized form, or 32 zero bytes for the first record) and `hash` (the SHA-3-256 hash of this record's serialized form computed over all fields except `hash` and `signature`, including action-specific fields such as the typed `extra` object). The latest chain head SHALL be exposed via `audit_read` and as a streamed metric on `smallaios/metrics/audit_fingerprint`.

#### Scenario: Chain head changes on append
- **WHEN** a new record is appended
- **THEN** the next `smallaios/metrics/audit_fingerprint` publication SHALL contain the new chain head

#### Scenario: External auditor verifies chain
- **WHEN** an external auditor reads the JSONL file and walks the chain
- **THEN** every record's `hash` SHALL be reproducible from its serialized fields
- **AND** every record's `prev_hash` SHALL match the previous record's `hash`
