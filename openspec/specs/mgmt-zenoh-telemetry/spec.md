# mgmt-zenoh-telemetry Specification

## Purpose
Defines the runtime measurements published under `smallaios/metrics/`, their
JSON fields and how often each is sent. The `mgmt` crate implements the
publisher as a library; no running service sends these messages yet.

## Requirements

### Requirement: Telemetry keyspace schema
The kernel SHALL publish runtime telemetry on the Zenoh keyspace `smallaios/metrics/<key>`. v1 keys SHALL include:

- `smallaios/metrics/cpu` — `{ ts, per_core: [{ id, util_pct }] }`
- `smallaios/metrics/mem` — `{ ts, heap_used_bytes, heap_cap_bytes, page_alloc_count, page_free_count }`
- `smallaios/metrics/inference` — `{ ts, per_model: [{ name, qps, p50_us, p99_us, error_count }] }`
- `smallaios/metrics/log` — streamed structured log records `{ ts, level, target, msg, fields }`
- `smallaios/metrics/audit_fingerprint` — the latest SHA-3-256 chain head `{ ts, hex_fingerprint, record_count }`

All payloads SHALL be JSON. The schema SHALL be additive: future fields appended; existing fields never renamed or repurposed.

#### Scenario: CPU metric round-trip
- **WHEN** a client subscribes to `smallaios/metrics/cpu` on a 4-core host
- **THEN** each received payload SHALL parse as the documented schema with `per_core` length 4

#### Scenario: Audit fingerprint streams
- **WHEN** a new audit record is appended to the chain
- **THEN** the next `smallaios/metrics/audit_fingerprint` publication SHALL contain the updated `record_count` and chain head

### Requirement: Per-key configurable cadence with adaptive option
Each metric key SHALL publish at a configurable interval, default 1 Hz. Bounds SHALL be enforced: minimum 100 ms, maximum 60 s. `mgmt/policy.toml` SHALL expose `metrics.<key>.interval_ms` per key.

An optional adaptive mode SHALL be supported per key via `metrics.<key>.adaptive = { threshold, fast_hz, slow_hz }`. When adaptive is enabled, the publisher SHALL upgrade to `fast_hz` when the chosen metric crosses `threshold` and SHALL revert to `slow_hz` when it falls below.

#### Scenario: Default 1 Hz cadence
- **WHEN** no override is configured
- **THEN** `smallaios/metrics/cpu` SHALL publish exactly once per 1000 ms ± 50 ms

#### Scenario: Operator tunes inference cadence
- **WHEN** `metrics.inference.interval_ms = 100` is set in `mgmt/policy.toml` and applied
- **THEN** `smallaios/metrics/inference` SHALL publish at 10 Hz

#### Scenario: Cadence below bound rejected
- **WHEN** `metrics.cpu.interval_ms = 50` is written to policy
- **THEN** the validator SHALL reject the value with `-EINVAL` and the previous interval SHALL remain in effect

#### Scenario: Adaptive mode upgrades on threshold cross
- **WHEN** `metrics.cpu.adaptive = { threshold: 80, fast_hz: 10, slow_hz: 1 }` is enabled
- **AND** any core's util_pct exceeds 80
- **THEN** the publisher SHALL switch to 10 Hz on `smallaios/metrics/cpu` until the metric falls back below threshold

### Requirement: `audit_fingerprint` carries `immudb_state` sub-field

The `smallaios/metrics/audit_fingerprint` keyspace payload SHALL gain a top-level `immudb_state` field per the additive-schema rule. The field SHALL be `null` unless the audit-fingerprint source supplies a verified remote state, and then an object `{ db, tx_id, tx_hash_hex, signature_hex, observed_ts_ns }`. `audit-export-fingerprint-cross-binding` specifies when a container supplies it.

This addition SHALL NOT modify the existing `ts`, `hex_fingerprint`, or `record_count` fields.

#### Scenario: Backwards-compatible consumer ignores new field
- **WHEN** a subscriber written against the v1 `audit_fingerprint` schema receives a payload from a host running this change
- **THEN** the subscriber SHALL still parse `ts`, `hex_fingerprint`, and `record_count` correctly
- **AND** the unknown `immudb_state` field SHALL be ignorable per the additive-schema rule

#### Scenario: New consumer reads both fingerprints
- **WHEN** a subscriber written against the new schema receives a payload whose `immudb_state` is an object
- **THEN** it SHALL read both `hex_fingerprint` (local SHA-3) and `immudb_state.tx_hash_hex` (remote SHA-256) from the same payload
