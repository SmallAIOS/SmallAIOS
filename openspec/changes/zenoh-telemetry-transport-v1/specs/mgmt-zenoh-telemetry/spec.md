# Spec Delta

## MODIFIED Requirements

### Requirement: Telemetry keyspace schema

The kernel SHALL publish runtime telemetry on the Zenoh keyspace `smallaios/metrics/<key>`. v1 keys SHALL include:

- `smallaios/metrics/cpu` — `{ ts, per_core: [{ id, util_pct }] }`
- `smallaios/metrics/mem` — `{ ts, heap_used_bytes, heap_cap_bytes, page_alloc_count, page_free_count }`
- `smallaios/metrics/inference` — `{ ts, per_model: [{ name, qps, p50_us, p99_us, error_count }] }`
- `smallaios/metrics/log` — streamed structured log records `{ ts, level, target, msg, fields }`
- `smallaios/metrics/audit_fingerprint` — the latest successfully flushed SHA-3-256 chain head `{ ts, hex_fingerprint, record_count }`

All payloads SHALL be JSON. The schema SHALL be additive: future fields appended; existing fields never renamed or repurposed. Audit fingerprints SHALL be sampled coherently after successful flush, without advertising an accepted but unflushed append as durable. Existing additive fields, including an optional audit-export binding when supplied, SHALL be preserved.

#### Scenario: CPU metric round-trip

- **WHEN** a client subscribes to `smallaios/metrics/cpu` on a 4-core host
- **THEN** each received payload SHALL parse as the documented schema with `per_core` length 4

#### Scenario: Audit fingerprint streams

- **WHEN** a new audit record is appended to the chain and successfully flushed
- **THEN** the next eligible `smallaios/metrics/audit_fingerprint` publication SHALL contain that updated `record_count` and chain head or a later coherently flushed state

#### Scenario: Due cadence tick before flush completes

- **WHEN** an audit append has been accepted but its flush remains incomplete across a publication deadline
- **THEN** that unflushed head and count SHALL NOT be published as durable
- **AND** successful completion of the flush SHALL leave the updated fingerprint eligible for the next publication opportunity

## ADDED Requirements

### Requirement: Production telemetry is externally observable

The enabled management session SHALL carry the existing CPU, memory, inference,
log and audit-fingerprint keyspaces to external subscribers using their existing
JSON schemas, additive-field compatibility and per-key cadence rules. Production
audit fingerprints SHALL reflect the actual durable local audit chain; synthetic
or stub values SHALL NOT be represented as live measurements. Supporting a key's
transport SHALL NOT count as implementing or validating that key's data collector.
Unavailable collection SHALL be exposed as unavailable in local status, not as a
fabricated healthy measurement.

An audit-fingerprint snapshot SHALL contain a coherent chain head and record
count from the same successfully flushed local audit state. Append acceptance
without a successful flush SHALL NOT advance the published durable snapshot;
authentication or configuration operations requiring durable acknowledgement
SHALL complete their flush before claiming that acknowledgement. The transport
SHALL preserve additive
fields supplied by the source without interpreting them as independent proof of
remote verification. The optional `immudb_state` schema and verified-state binding
remain owned by `verifiable-audit-log-v1`; that binding SHALL NOT be considered
complete until the combined production path is observed by an external subscriber.

#### Scenario: Published fingerprint matches durable audit history

- **WHEN** a real audit append is successfully flushed while the management session is ready
- **THEN** the next eligible audit-fingerprint publication SHALL contain a coherent chain head and count that includes that record or a later durable audit state
- **AND** an independent external subscriber SHALL receive JSON with the existing `ts`, `hex_fingerprint` and `record_count` meanings preserved

#### Scenario: Failed audit flush cannot advance the durable fingerprint

- **WHEN** an audit append has been accepted but its subsequent flush fails
- **THEN** telemetry SHALL retain the last successfully flushed chain head and count
- **AND** it SHALL report unavailable or stale durability state rather than advertise the unflushed head as durable

#### Scenario: Additive payload fields survive transport

- **WHEN** the telemetry source includes an optional additive field in a valid fingerprint payload
- **THEN** the external subscriber SHALL receive that field without renaming, truncation or reinterpretation
- **AND** a consumer reading only the original fingerprint fields SHALL still parse the payload

#### Scenario: Source unavailable

- **WHEN** a production metric source cannot provide a current measurement
- **THEN** the system SHALL report that collection is unavailable
- **AND** it SHALL NOT substitute a stub payload and report successful live collection

### Requirement: Bounded publication and audit fingerprint recovery

Publication SHALL NOT perform network I/O or wait for network progress on the
audit producer's path. Pending and in-flight publication data together SHALL
respect one finite total retained-payload byte limit and a finite item limit;
serialized copies SHALL count against that byte limit. A slow or disconnected
peer SHALL NOT cause unbounded buffering, concurrent attempts or retry work per
unit of time. Retry attempts over the lifetime of an enabled session SHALL NOT
be exhausted merely because an outage lasts a long time. Oversized individual
publications SHALL be rejected with an observable size failure rather than
silently truncated.

Superseded audit-fingerprint observations SHALL be coalesced to the latest
coherent state. A failed send SHALL retain the obligation to publish the latest
fingerprint even if no further audit record is appended. An older in-flight
completion SHALL NOT erase a newer pending fingerprint. Recovery SHALL publish
the latest fingerprint at the next eligible cadence opportunity after session
readiness, without replaying an unbounded history or violating cadence limits.
Publication attempts SHALL remain bounded by the per-key cadence and retry
policy; a recoverable failure SHALL NOT trigger a busy loop. Retries SHALL NOT
claim exactly-once delivery, and consumers SHALL be able to receive duplicates.

For keys that represent event streams rather than snapshots, overload SHALL
preserve the ordering of retained records and expose the number of dropped
records. The transport SHALL NOT claim to retain an unlimited disconnected log
history.

#### Scenario: Audit writer continues under a stalled peer

- **WHEN** the subscriber or router stops consuming publications and the byte or item limit is reached
- **THEN** audit appends SHALL complete without waiting for network progress
- **AND** retained pending and in-flight publication data SHALL remain within both limits
- **AND** overload and any dropped stream records SHALL be visible in local status

#### Scenario: Failed fingerprint retries without another audit append

- **WHEN** a fingerprint send fails and no further audit record is appended
- **AND** an authenticated session subsequently becomes ready
- **THEN** the latest fingerprint SHALL be attempted at the next eligible cadence opportunity
- **AND** successful local snapshot creation alone SHALL NOT clear the retry obligation

#### Scenario: Newer fingerprint arrives while an older send completes

- **WHEN** an older publication is in flight and the local audit chain advances
- **THEN** completion of the older send SHALL NOT mark the newer fingerprint as published
- **AND** the latest coherent fingerprint SHALL remain eligible for the next publication opportunity

#### Scenario: Oversized publication

- **WHEN** a valid source payload exceeds the supported publication size limit
- **THEN** the payload SHALL NOT be sent or silently shortened
- **AND** local status SHALL identify a size-limit failure without logging its contents

### Requirement: Truthful secret-free publication status

Authenticated local management status SHALL distinguish source observation,
transport readiness, successful local transport submission, and publication
failure. It SHALL expose pending/stale fingerprint state, retry state and bounded
failure/drop counters. A locally accepted fire-and-forget publication SHALL NOT
be described as confirmed subscriber receipt. Network errors SHALL NOT turn a
stale last-success record into a current success, and disabled transport SHALL
NOT be described as connected. Status and diagnostic logs SHALL omit credentials,
bearer tokens, private keys and raw untrusted peer error text.

#### Scenario: Connected but publication failed

- **WHEN** transport remains connected but the latest fingerprint cannot be submitted
- **THEN** status SHALL expose that publication failure and the pending or stale fingerprint
- **AND** any prior success SHALL remain identifiable as a prior observation

#### Scenario: Local submission is not subscriber acknowledgement

- **WHEN** a fire-and-forget publication is accepted by the local transport
- **THEN** status SHALL report local submission without asserting external subscriber receipt
- **AND** interoperability acceptance SHALL still require independently observed subscriber output
