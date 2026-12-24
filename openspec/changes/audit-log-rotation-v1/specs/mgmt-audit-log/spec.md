# Spec Delta

## MODIFIED Requirements

### Requirement: Hybrid rotation with hard failsafe
The audit log SHALL rotate based on the first of two thresholds: size (`audit.rotate_size_bytes`, default 16 MiB) or age (`audit.rotate_age_hours`, default 24). Rotated archives SHALL be stored uncompressed as `log.<n>.jsonl`, where `log.1.jsonl` is the newest. The most recent `audit.keep_archives` archives SHALL be retained (default 8); older archives SHALL be deleted on rotation. A log holding nothing but its own rotation record SHALL NOT rotate by age.

Independently, the system SHALL enforce `audit.max_total_disk_bytes` (default 256 MiB) as a hard failsafe. When the total disk usage of the active log plus archives exceeds the failsafe, the oldest archive SHALL be evicted regardless of `keep_archives`.

The container's `/data/audit/log.jsonl` SHALL use these defaults; it does not read `audit.*` settings from `mgmt/policy.toml`.

#### Scenario: Size threshold rotates
- **WHEN** `log.jsonl` exceeds 16 MiB
- **THEN** it SHALL become `log.1.jsonl` and a new `log.jsonl` SHALL be created
- **AND** existing archives SHALL be shifted (`log.1.jsonl` → `log.2.jsonl`, etc.)

#### Scenario: Failsafe evicts beyond keep_archives
- **WHEN** the total of `log.jsonl` plus archives exceeds `audit.max_total_disk_bytes` while fewer than `keep_archives` archives exist
- **THEN** the oldest archive SHALL be deleted, repeatedly, until the total is within the limit or no archive remains

#### Scenario: Age threshold rotates with low traffic
- **WHEN** 24 hours pass since last rotation and the log is only 2 MiB
- **THEN** rotation SHALL occur on the next scheduled check

#### Scenario: Idle log does not rotate by age
- **WHEN** 24 hours pass and the active log holds only its rotation record
- **THEN** no rotation SHALL occur

### Requirement: Container service audit events

With `audit-export` built and `enabled = true`, the HTTP container SHALL append `container_start` before HTTP binds, `model_load` per discovered model, `container_ready`, one `http_request_summary` per 60 s window for each route and model that served requests, and `container_stop`, each with `who = "kernel"` and `surface = kernel`. It SHALL NOT append per-request records or record bodies, prompts, headers, raw paths, client addresses or unknown model names. Shutdown SHALL also append the partial last window. The probe routes `/healthz`, `/readyz` and `/metrics` SHALL NOT be summarised. Requests matching no route SHALL be counted under `unmatched`, and requests without a model accepted at boot under `-`.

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

## ADDED Requirements

### Requirement: Chain and numbering continue across rotated files

The first record of every rotated-in file SHALL be `audit_log_rotated`, with `who = "kernel"`, `prev_hash` equal to the hash of the last record in the previous file, and `extra` holding `previous_records` (the number of records before it since the chain began) and `reason` (`size` or `age`). It SHALL be hashed, counted and offered for export like any other record. Start-up SHALL verify the active file and its link to the newest archive, SHALL NOT read the other archives, and SHALL continue the count from `previous_records`.

#### Scenario: Restart after rotation keeps record numbers
- **WHEN** a log rotates after 5,000 records, two more records follow the rotation record, and the process restarts
- **THEN** the next record SHALL be number 5,004 and SHALL chain to the last one
- **AND** no export key SHALL be used twice

#### Scenario: Auditor walks the retained files
- **WHEN** an external auditor reads the retained archives from the highest number down, then `log.jsonl`
- **THEN** every `prev_hash` SHALL match the previous record's `hash`, including across files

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

An interrupted rotation SHALL be completed or undone at the next start without losing, repeating or renumbering a durable record. A rotation that fails before the switch-over SHALL leave the active log in use, SHALL NOT fail the append that preceded it, SHALL be reported once on stderr, and SHALL be retried later. If a failed switch-over cannot be undone, the process SHALL refuse later audit writes until it is restarted. Only one process at a time SHALL own the audit directory, including during a rotation.

#### Scenario: Exporter file inside the log directory
- **WHEN** the exporter configuration names a token, state or trust-store file in the audit log's directory
- **THEN** the log SHALL NOT be opened and the file SHALL be left unchanged

#### Scenario: Process killed at any step
- **WHEN** the process is killed at any point during a rotation and is started again
- **THEN** the chain SHALL verify, every record that was durable before the rotation SHALL still be on disk unless the retention limits deleted its archive, and new records SHALL continue the numbering

#### Scenario: No space for the new file
- **WHEN** the new file cannot be created or synced
- **THEN** records SHALL keep going to the current file and the rotation SHALL be tried again at a later check

#### Scenario: Second process during rotation
- **WHEN** another process tries to open the audit log while its owner is rotating it
- **THEN** it SHALL be refused, and SHALL NOT create or change any audit file
