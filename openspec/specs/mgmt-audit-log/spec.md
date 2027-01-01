# mgmt-audit-log Specification

## Purpose
Defines the tamper-evident audit log: the record fields, the hash chain,
flushing and rotation, and the records that the audit exporter and the
container service write. The container writes this log when it is built with
`audit-export`. Signed checkpoints are off by default and refused while no
signer exists. The kernel's own denial records are not connected yet.

## Requirements

### Requirement: Audit record fields
Every audit record SHALL have the fields `{ ts, who, surface, action, before, after, code, prev_hash, hash }`. `ts` is a UNIX nanosecond timestamp. `who` is the user identity (`root`, an Operator name, a Viewer name, or `kernel` for system events), `audit-export` for records written by the audit exporter, or `<role>:<user>@tty/session:<id>` for a session of the container management console. `surface` is one of `tty`, `zenoh`, `toml`, `kernel`. `action` is the verb (`auth_login`, `auth_logout`, `model_load`, `config_write`, `DENY:<syscall>`, `auto_logout`, `firstboot_complete`, etc.). `before` and `after` are JSON values for config writes (null for non-write actions). `code` is the result code (`0` on success, negative POSIX errno on failure).

A record SHALL also carry the additional top-level fields its action defines: `path` for `config_write`, `model` for `model_load`, `count` for `DENY_BURST`, `signature` for a signed `checkpoint`, and a typed `extra` JSON object for actions that define metadata, such as the exporter actions and `http_request_summary`.

#### Scenario: Successful login record
- **WHEN** Root logs in via TTY, outside the container management console, at time t
- **THEN** the audit ring SHALL contain `{ ts: t, who: "root", surface: "tty", action: "auth_login", code: 0, ... }`

#### Scenario: Config write captures before/after
- **WHEN** Root writes `metrics.cpu.interval_ms` from 1000 to 500
- **THEN** the audit record SHALL contain `before: 1000, after: 500`

### Requirement: In-memory ring with periodic flush
The audit ring SHALL be a fixed-size in-memory buffer of 16 MiB (4 KiB × 4096 records). A background flusher SHALL append new records to `/data/audit/log.jsonl` every 1 second or immediately on auth events (`auth_login`, `auth_logout`, `auto_logout`, `auth_create_user`, `auth_change_password`).

#### Scenario: Flush cadence under steady load
- **WHEN** records are appended at ~10/s
- **THEN** the on-disk file SHALL gain those records within 1100 ms of their creation

#### Scenario: Auth event flushes immediately
- **WHEN** an `auth_login` record is appended
- **THEN** the on-disk file SHALL contain that record before the next non-auth syscall completes

### Requirement: Hybrid rotation with hard failsafe
The audit log SHALL rotate based on the first of two thresholds: size (`audit.rotate_size_bytes`, default 16 MiB) or age (`audit.rotate_age_hours`, default 24). Rotated archives SHALL be stored uncompressed as `log.<n>.jsonl`, where `log.1.jsonl` is the newest. The most recent `audit.keep_archives` archives SHALL be retained (default 8); older archives SHALL be deleted on rotation. A log holding nothing but its own rotation record SHALL NOT rotate by age.

#### Scenario: Size threshold rotates
- **WHEN** `log.jsonl` exceeds 16 MiB
- **THEN** it SHALL become `log.1.jsonl` and a new `log.jsonl` SHALL be created
- **AND** existing archives SHALL be shifted (`log.1.jsonl` → `log.2.jsonl`, etc.)

#### Scenario: Age threshold rotates with low traffic
- **WHEN** 24 hours pass since last rotation and the log is only 2 MiB
- **THEN** rotation SHALL occur on the next scheduled check

#### Scenario: Idle log does not rotate by age
- **WHEN** 24 hours pass and the active log holds only its rotation record
- **THEN** no rotation SHALL occur

### Requirement: Total disk usage failsafe
Independently of the rotation thresholds, the system SHALL enforce `audit.max_total_disk_bytes` (default 256 MiB) as a hard failsafe. When the total disk usage of the active log plus archives exceeds the failsafe, the oldest archive SHALL be evicted regardless of `keep_archives`.

The container's `/data/audit/log.jsonl` SHALL use the defaults of the rotation and failsafe settings; it does not read `audit.*` settings from `mgmt/policy.toml`.

#### Scenario: Failsafe evicts beyond keep_archives
- **WHEN** the total of `log.jsonl` plus archives exceeds `audit.max_total_disk_bytes` while fewer than `keep_archives` archives exist
- **THEN** the oldest archive SHALL be deleted, repeatedly, until the total is within the limit or no archive remains

### Requirement: SHA-3-256 hash chain
Every record SHALL include `prev_hash` (the SHA-3-256 hash of the immediately preceding record's serialized form, or 32 zero bytes for the first record) and `hash` (the SHA-3-256 hash of this record's serialized form computed over all fields except `hash` and `signature`, including action-specific fields such as the typed `extra` object). The latest chain head SHALL be exposed via `audit_read` and as a streamed metric on `smallaios/metrics/audit_fingerprint`.

#### Scenario: Chain head changes on append
- **WHEN** a new record is appended
- **THEN** the next `smallaios/metrics/audit_fingerprint` publication SHALL contain the new chain head

#### Scenario: External auditor verifies chain
- **WHEN** an external auditor reads the JSONL file and walks the chain
- **THEN** every record's `hash` SHALL be reproducible from its serialized fields
- **AND** every record's `prev_hash` SHALL match the previous record's `hash`

### Requirement: Optional ML-DSA-65 signed checkpoints
When `audit.signed_checkpoints.enabled = true` is set in `mgmt/policy.toml`, the kernel SHALL sign every Nth chain head with the kernel-held ML-DSA-65 key, where N is `audit.signed_checkpoints.interval` (default 1024). Signed checkpoints SHALL be appended as records with `action = "checkpoint"` and a `signature` field holding the signature bytes.

#### Scenario: Signed checkpoint emitted at interval
- **WHEN** signed checkpoints are enabled with interval 1024
- **AND** the 1024th, 2048th, ... record is appended
- **THEN** a checkpoint record SHALL be appended immediately after, with a valid ML-DSA-65 signature over the chain head

#### Scenario: Off-box verifier detects tampering
- **WHEN** an attacker rewrites a record between two checkpoints
- **THEN** an external verifier with the public key SHALL detect signature mismatch on the next checkpoint and report tampering

### Requirement: Denial audit with rate limit
Every `min_role` denial SHALL be appended to the audit ring with `action = "DENY:<syscall>"` and `code = -EPERM`. To prevent log flooding, denials from a single user SHALL be rate-limited to 10 per second; excess denials SHALL be coalesced into a single `action = "DENY_BURST"` record with a count.

#### Scenario: Single denial recorded
- **WHEN** an Operator calls `system_power(REBOOT)`
- **THEN** an audit record `{ who: "<op>", action: "DENY:system_power", code: -1 }` SHALL be appended

#### Scenario: Rapid denials coalesced
- **WHEN** an automated client triggers 200 denials in 1 second
- **THEN** the first 10 SHALL be recorded individually
- **AND** the remaining 190 SHALL be coalesced into one `DENY_BURST` record with `count: 190`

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

With `audit-export` built and `enabled = true`, the HTTP container SHALL append `container_start` before HTTP binds, `model_load` per discovered model, `container_ready`, one `http_request_summary` per 60 s window for each route and model that served requests, and `container_stop`, each with `who = "kernel"` and `surface = kernel`. Shutdown SHALL also append the partial last window.

#### Scenario: Boot inventory audits each model
- **WHEN** an enabled container discovers one servable and one rejected model
- **THEN** it SHALL append `model_load` with `code = 0` for the first and a negative errno for the second, then `container_ready`

#### Scenario: Unusable audit storage refuses startup before bind
- **WHEN** `container_start` cannot be appended and flushed
- **THEN** the container SHALL exit before HTTP binds

#### Scenario: Local append failure stops service auditing without stopping inference
- **WHEN** appending a summary fails
- **THEN** no further HTTP-mode record SHALL be appended in that process
- **AND** inference requests SHALL still be served

#### Scenario: Disabled exporter records nothing in HTTP mode
- **WHEN** `enabled = false` or the `audit-export` feature is absent
- **THEN** no container service record SHALL be appended and no `/data/audit` file SHALL be created

### Requirement: HTTP request summaries

The HTTP container SHALL NOT append per-request records or record bodies, prompts, headers, raw paths, client addresses or unknown model names. The probe routes `/healthz`, `/readyz` and `/metrics` SHALL NOT be summarised. Requests matching no route SHALL be counted under `unmatched`, and requests without a model accepted at boot under `-`.

#### Scenario: Requests are summarised per window
- **WHEN** a route other than a probe route serves requests for one model during a 60 s window
- **THEN** one `http_request_summary` SHALL be appended for that route and model with its outcome counts
- **AND** a window with no requests SHALL append nothing

### Requirement: Excluded actions still chain locally

Records carrying any of the seven new actions SHALL participate in the local SHA-3-256 hash chain regardless of whether they appear in `[record_filter] exclude_actions`. Exclusion applies only to the off-box export pipeline; the local chain remains complete and verifiable on-box.

#### Scenario: Excluded record still hashed locally
- **WHEN** `audit_export_attempt` is in `exclude_actions` and one is appended
- **THEN** the record SHALL participate in the local hash chain
- **AND** the next coherent audit fingerprint snapshot SHALL reflect the new chain head
- **AND** the record SHALL NOT be shipped to immudb

### Requirement: Chain and numbering continue across rotated files

The first record of every rotated-in file SHALL be `audit_log_rotated`, with `who = "kernel"`, `prev_hash` equal to the hash of the last record in the previous file, and `extra` holding `previous_records` (the number of records before it since the chain began) and `reason` (`size` or `age`). It SHALL be hashed, counted and offered for export like any other record.

#### Scenario: Auditor walks the retained files
- **WHEN** an external auditor reads the retained archives from the highest number down, then `log.jsonl`
- **THEN** every `prev_hash` SHALL match the previous record's `hash`, including across files

### Requirement: Start-up verifies the active file and its link to the newest archive

Start-up SHALL verify the active file and its link to the newest archive, SHALL NOT read the other archives, and SHALL continue the count from `previous_records`.

#### Scenario: Restart after rotation keeps record numbers
- **WHEN** a log rotates after 5,000 records, two more records follow the rotation record, and the process restarts
- **THEN** the next record SHALL be number 5,004 and SHALL chain to the last one
- **AND** no export key SHALL be used twice

#### Scenario: Older archives moved off the volume
- **WHEN** the operator has moved archives away and a valid `log.jsonl` remains
- **THEN** start-up SHALL succeed and continue the chain

#### Scenario: Newest archive does not fit the active file
- **WHEN** `log.1.jsonl` exists and the hash of its last record differs from the `prev_hash` of the active file's first record
- **THEN** start-up SHALL refuse the log and name both files

#### Scenario: Active file missing
- **WHEN** archives exist, `log.jsonl` does not, and no interrupted rotation can be completed
- **THEN** start-up SHALL refuse instead of beginning a new chain

### Requirement: Rotation survives interruption and full disks

An interrupted rotation SHALL be completed or undone at the next start without losing, repeating or renumbering a durable record. A rotation that fails before the switch-over SHALL leave the active log in use, SHALL NOT fail the append that preceded it, SHALL be reported once on stderr, and SHALL be retried later. If a failed switch-over cannot be undone, the process SHALL refuse later audit writes until it is restarted.

#### Scenario: Exporter file inside the log directory
- **WHEN** the exporter configuration names a token, state or trust-store file in the audit log's directory
- **THEN** the log SHALL NOT be opened and the file SHALL be left unchanged

#### Scenario: Process killed at any step
- **WHEN** the process is killed at any point during a rotation and is started again
- **THEN** the chain SHALL verify, every record that was durable before the rotation SHALL still be on disk unless the retention limits deleted its archive, and new records SHALL continue the numbering

#### Scenario: No space for the new file
- **WHEN** the new file cannot be created or synced
- **THEN** records SHALL keep going to the current file and the rotation SHALL be tried again at a later check

### Requirement: One process owns the audit directory

Only one process at a time SHALL own the audit directory, including during a rotation.

#### Scenario: Second process during rotation
- **WHEN** another process tries to open the audit log while its owner is rotating it
- **THEN** it SHALL be refused, and SHALL NOT create or change any audit file
