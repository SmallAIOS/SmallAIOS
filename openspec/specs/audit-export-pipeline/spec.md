# audit-export-pipeline Specification

## Purpose

Defines how the audit exporter takes committed records from the local audit ring, batches and retries them, and halts or resumes export. The audit producer never blocks and no record is acknowledged before its remote state is verified and saved.

## Requirements

### Requirement: Audit ring fan-out tap

When enabled, the `audit-export/` exporter SHALL register as the single subscriber of the `mgmt-audit-log` audit ring. Each new record SHALL be offered to the exporter after the local JSONL writer has accepted it; a rejected offer SHALL NOT affect the local record. In v1, one serialized audit ring SHALL produce into a single-producer/single-consumer (SPSC) handoff consumed by one exporter worker.

#### Scenario: Exporter disabled = zero overhead
- **WHEN** `[exporter] enabled = false`
- **THEN** the exporter SHALL not register a tap on the audit ring
- **AND** new audit records SHALL incur no additional CPU or memory beyond the existing fan-out

### Requirement: Non-blocking audit ring fan-out tap

The tap SHALL be non-blocking on the producer side, with preallocated storage and no waits for locks or a consumer; an exporter that cannot keep up SHALL drop records inside its own buffer, never block the producer or delay the JSONL flusher.

#### Scenario: Producer never blocks on exporter
- **WHEN** the exporter's in-memory buffer is full and a new audit record is appended
- **THEN** the audit producer SHALL return immediately
- **AND** the oldest record in the exporter buffer SHALL be evicted
- **AND** the local JSONL log SHALL already contain the new record

#### Scenario: Paused consumer cannot stall producer
- **WHEN** the exporter consumer is paused during handoff processing
- **AND** the producer continues appending records beyond the buffer capacity
- **THEN** producer enqueues SHALL finish without waiting for the consumer
- **AND** only complete, coherently copied records SHALL become eligible for export

### Requirement: Stable record identity across handoff lifetimes

Every accepted record SHALL retain its local ring's one-based u64 committed
ordinal. The ordinal SHALL be restored by complete verified history replay,
never assigned from queue offsets or retry attempts. The immudb key SHALL be
`audit/{host_id}/{ts_ns:020}/{ordinal:016x}`, using the shared persistent host
UUID, the original record timestamp, and 16 lowercase hex ordinal digits.
Ordinal exhaustion SHALL fail closed before reusing an identifier.

#### Scenario: Retry and restart do not rename a record
- **WHEN** a batch is retried or the local chain is replayed before new writes
- **THEN** the original record's key SHALL remain unchanged across retries
- **AND** new records SHALL continue the restored ordinal sequence
- **AND** identical or regressing timestamps SHALL NOT reset that sequence

### Requirement: Batching policy

Records SHALL be batched for transmission. A batch SHALL be cut and dispatched when any condition first holds: (a) `batch_size` records have accumulated since the previous dispatch (default 100, range 1–10,000); (b) `batch_interval_ms` milliseconds have elapsed since the previous dispatch (default 1000, range 100–60,000); or (c) the encoded request would exceed the 4 MiB gRPC message limit by adding another record. The first two bounds SHALL be operator-configurable in `immudb.toml`.

#### Scenario: Size threshold triggers dispatch
- **WHEN** 100 records have been accepted by the batcher and only 200 ms have elapsed
- **THEN** a batch of 100 records SHALL be dispatched immediately

#### Scenario: Empty interval emits no batch
- **WHEN** no records have been accepted in the previous 1000 ms
- **THEN** no batch SHALL be dispatched
- **AND** the connection SHALL remain idle

### Requirement: Batch size under the wire limit

`batch_size` SHALL be an upper record-count limit, not permission to exceed the wire limit. A proven conservative encoded-size bound MAY cut the batch earlier.

#### Scenario: Large configured batches split safely
- **WHEN** a pending prefix exceeds the wire limit before reaching `batch_size`
- **THEN** the exporter SHALL send a bounded prefix and retain the remainder
- **AND** successful acknowledgement SHALL remove only that exact prefix
- **AND** retries SHALL retain original record keys and queue ordering
- **AND** no second pending-record reservoir SHALL be created

### Requirement: Batch interval timing

Before the first dispatch, the interval SHALL run from the arrival of the first pending record. Evicting pending records SHALL NOT postpone the interval. A dispatch that fails SHALL NOT restart it: the retry waits for the backoff only.

#### Scenario: Time threshold triggers dispatch
- **WHEN** 3 records have been accepted and 1000 ms have elapsed since the previous dispatch
- **THEN** a batch of 3 records SHALL be dispatched
- **AND** the elapsed-time clock SHALL reset

#### Scenario: Sustained eviction does not postpone dispatch
- **WHEN** records arrive so fast that the buffer evicts every record before it is `batch_interval_ms` old, and neither the count nor the size bound is reached
- **THEN** a batch SHALL still be dispatched every `batch_interval_ms`

### Requirement: Server per-transaction entry limit

Each dispatched batch SHALL contain at most 1,024 records, immudb v1.11.0's default per-database transaction entry limit, even when `batch_size` is larger. When `batch_size` exceeds 1,024, a batch SHALL be dispatched as soon as 1,024 records are pending. If producer appends race with the copy of a due batch, the exporter MAY discard the short copy and copy again; once `batch_interval_ms` has elapsed it SHALL accept a shorter prefix.

#### Scenario: Batch size above the entry limit splits
- **WHEN** `batch_size = 5000` and 3,000 small records are pending
- **THEN** a 1,024-record prefix SHALL be dispatched immediately
- **AND** acknowledgement SHALL remove only that prefix
- **AND** no request SHALL carry more than 1,024 entries

#### Scenario: Entry-limit rejection halts without acknowledgement
- **WHEN** the server rejects a batch with gRPC status UNKNOWN (2)
- **THEN** the exporter SHALL halt with `audit_export_decode_failure` recording `grpc_status`
- **AND** SHALL NOT acknowledge any pending record

### Requirement: Bounded in-memory ring buffer with drop-oldest

The exporter SHALL maintain a bounded in-memory ring buffer for batched records awaiting transmission. The buffer's byte capacity SHALL be configured via `buffer_bytes` (default 4,194,304 = 4 MiB, range 1 MiB – 64 MiB). When a new record cannot fit, the oldest record SHALL be evicted to make room; the producer SHALL NOT block.

The handoff and batcher SHALL share this one pending-record byte budget.
They SHALL NOT each allocate an independent `buffer_bytes` pending queue.
Retry restoration SHALL preserve the same bound and drop-oldest ordering.

The buffer SHALL emit a `audit_export_overflow` record back into the audit ring at most once per minute summarizing the count of dropped records over the prior interval.

#### Scenario: Sustained overflow logs once per minute
- **WHEN** records are appended at 10,000/s for 5 minutes and the buffer is at 4 MiB
- **THEN** at most 5 `audit_export_overflow` records SHALL be emitted (one per minute)
- **AND** each SHALL contain the count of records dropped during that minute

#### Scenario: Buffer below capacity does not drop
- **WHEN** 1,000 records accumulate against a 4 MiB buffer and the endpoint is reachable
- **THEN** all 1,000 records SHALL be transmitted in subsequent batches
- **AND** no `audit_export_overflow` SHALL be emitted

### Requirement: Exponential backoff on transport failure

On gRPC `UNAVAILABLE`, `DEADLINE_EXCEEDED`, `RESOURCE_EXHAUSTED`, or a connection-level error, the exporter SHALL apply exponential backoff with an initial delay of `backoff_initial_ms` (default 10,000) and a cap of `backoff_cap_ms` (default 300,000). The delay SHALL double on each consecutive failure and reset on the first success.

The connection-level errors are: a connect failure; a socket error or timeout; the peer closing the connection; a failed TLS handshake exchange (the peer closes, sends an alert other than `protocol_version`, breaks the handshake message sequence, or sends a malformed handshake message, a HelloRetryRequest that is not a PQC refusal, or no ALPN `h2` selection); a TLS alert or an unexpected handshake message on an established connection; an HTTP/2 GOAWAY with any error code; and a reset of the request's own stream. They SHALL back off whenever they occur, including while the connection is idle between batches or before a request is completely sent.

A failure of the TLS version, certificate, pin or PQC policy, of TLS record framing or key exchange, or of record or Finished authentication, is not a connection-level error. It SHALL halt export with `audit_export_proof_failure`, during and after the handshake. An HTTP/2 framing violation SHALL halt export with `audit_export_decode_failure`.

`UNAUTHENTICATED` and `PERMISSION_DENIED` SHALL NOT trigger retries. The exporter SHALL emit one `audit_export_attempt` record with `code = -EACCES` and `extra.grpc_status` when it halts, then one `audit_export_attempt` record with `code = -EACCES` per minute, and SHALL NOT attempt new batches until the token file changes or the configuration is reloaded.

These rules SHALL apply to a gRPC status whether it arrives in trailers after a response body or in a trailers-only response.

#### Scenario: Backoff doubles up to cap
- **WHEN** the endpoint is unreachable for 30 minutes
- **THEN** retry attempts SHALL occur at 10 s, 20 s, 40 s, 80 s, 160 s, then 300 s (cap), then every 300 s

#### Scenario: First success resets backoff
- **WHEN** retry attempt #5 succeeds after a 160 s delay
- **THEN** the next failure SHALL begin again at 10 s

#### Scenario: UNAUTHENTICATED stops retries
- **WHEN** the endpoint returns gRPC `UNAUTHENTICATED` on the first batch
- **THEN** the exporter SHALL NOT retry
- **AND** SHALL emit one `audit_export_attempt code = -EACCES` record per minute
- **AND** SHALL resume only when the token file changes or the config is reloaded

#### Scenario: Lost connection backs off
- **WHEN** the peer closes the connection during the TLS handshake, sends GOAWAY, or resets the request's stream
- **THEN** the exporter SHALL back off and keep every pending record
- **AND** SHALL NOT append `audit_export_proof_failure` or `audit_export_decode_failure`

#### Scenario: Forged record halts
- **WHEN** a TLS record fails authentication on an established connection
- **THEN** the exporter SHALL halt with `audit_export_proof_failure` and SHALL NOT retry

### Requirement: Resume after a token file change

After an authorization halt (`UNAUTHENTICATED`, `PERMISSION_DENIED` or an unusable token file) or an `audit_export_decode_failure` halt, a change of the configured token file SHALL resume export without a restart or configuration write. The exporter SHALL then load the new token and authenticate the saved state against the server again before it sends any record. Pending records SHALL keep their order, keys and values, subject only to the buffer's drop-oldest limit. While the token file is unchanged, the exporter SHALL NOT retry by itself, and it SHALL NOT interpret the server's error message.

A token file change SHALL NOT clear an `audit_export_proof_failure` or `audit_export_rollback_suspected` halt.

#### Scenario: Restarted immudb no longer knows the token
- **WHEN** immudb v1.11.0 restarts, forgets its login sessions and answers the old token with gRPC status 2 or 13
- **THEN** the exporter SHALL halt with `audit_export_decode_failure` and `extra.grpc_status` set to that status
- **AND** when the operator replaces the token file with a valid new token, it SHALL authenticate the saved state again and then send the pending records with unchanged keys and values

#### Scenario: Cause was not the token
- **WHEN** the token file changes after a decode-failure halt whose cause remains
- **THEN** the exporter SHALL halt again without acknowledging any pending record

#### Scenario: Token change does not clear a verification halt
- **WHEN** the exporter is halted by `audit_export_proof_failure` or `audit_export_rollback_suspected` and the token file changes
- **THEN** it SHALL stay halted and SHALL NOT send any request

### Requirement: Self-feedback loop prevention

Records produced by the exporter itself — `audit_export_attempt`, `audit_export_overflow`, `audit_export_proof_failure`, `audit_export_rollback_suspected`, `audit_export_decode_failure`, `audit_export_state_init`, and `immudb_state` — SHALL be excluded from export by default via the `[record_filter] exclude_actions` list. They remain visible in the local audit ring and the local JSONL file; they are simply not shipped to immudb.

An operator MAY remove items from `exclude_actions` at their own risk; the documented warning SHALL note that doing so can produce unbounded export traffic in the presence of sustained failures.

#### Scenario: Default config excludes exporter self-records
- **WHEN** the default configuration is in effect
- **THEN** `exclude_actions` SHALL contain at minimum `["audit_export_attempt", "audit_export_overflow", "audit_export_proof_failure", "audit_export_rollback_suspected", "audit_export_decode_failure", "audit_export_state_init", "immudb_state"]`

#### Scenario: Excluded record never enters batch
- **WHEN** an `audit_export_attempt` record is appended to the audit ring
- **AND** that action is in `exclude_actions`
- **THEN** the batcher SHALL skip it
- **AND** SHALL NOT include it in any subsequent `VerifiableSet`

#### Scenario: Container service records are exported by default
- **WHEN** the default `exclude_actions` is in effect and the HTTP container appends `container_start`, `model_load` or `http_request_summary`
- **THEN** those records SHALL pass the record filter and be eligible for export
