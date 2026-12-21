## ADDED Requirements

### Requirement: Dual fingerprint snapshot

When `[exporter] enabled = true`, the container SHALL keep an in-process snapshot pairing the local chain head (`hex_fingerprint`) and `record_count` with the latest verified immudb state as `immudb_state` `{ db, tx_id, tx_hash_hex, signature_hex, observed_ts_ns }`. It SHALL take a new state only after that state is verified, saved and recorded by a flushed `immudb_state` audit record. Each exporter start, including after a restart, SHALL begin at `null`, and disabling SHALL reset it to `null`.

#### Scenario: No verified state reports null
- **WHEN** `[exporter] enabled = false`, or the current exporter generation has not yet saved a verified state, even if `last_state.bin` holds one from an earlier run
- **THEN** no exporter state SHALL be supplied, and an audit fingerprint built from the local chain SHALL contain `immudb_state: null`
- **AND** its `hex_fingerprint` and `record_count` SHALL keep their existing meanings

#### Scenario: Verified save populates the snapshot
- **WHEN** the worker has verified and saved a `VerifiableSet` reply and durably flushed the matching `immudb_state` audit record
- **THEN** the snapshot's `immudb_state.tx_id` SHALL equal the saved state's transaction ID
- **AND** it SHALL contain a non-empty `signature_hex`
- **AND** its `hex_fingerprint` and `record_count` SHALL include that `immudb_state` record

#### Scenario: Failed local recording or disabled generation exposes nothing new
- **WHEN** appending or flushing the `immudb_state` audit record fails, or a reply arrives after its exporter generation was disabled
- **THEN** the snapshot SHALL keep its previous value, or `null` for a disabled generation
- **AND** a re-enabled exporter SHALL start a new generation with `immudb_state: null`

### Requirement: Per-record dual digest

Every record shipped via `VerifiableSet` SHALL embed both the local SHA-3-256 digest (the source audit record's existing `hash` field) and an SHA-256 audit-content digest. Both SHALL cover the existing canonical audit-chain byte serialization (`mgmt::audit::serialize_for_hash`), excluding the record's own `hash` and `signature` fields while including its previous chain hash and action-specific fields. They SHALL NOT hash the JSONL serialization or the envelope itself. The shipped value SHALL be JSON of the form:

```json
{
  "record": { /* original audit record */ },
  "local_sha3": "<64 hex chars>",
  "remote_sha256": "<64 hex chars>"
}
```

The digest fields SHALL support offline cross-verification: an auditor walking the immudb tree SHALL be able to verify each shipped record's on-box SHA-3 chain hash, and its link to the preceding local record when that record was also shipped, without contacting the box. The embedded `remote_sha256` SHALL NOT be described as immudb's entry or tree digest. Immudb independently commits the complete wrapped value, and the client SHALL verify the returned transaction against each exact requested key and value before acknowledging the batch.

#### Scenario: Both digests present and self-consistent
- **WHEN** any record is decoded from the immudb tree
- **THEN** `local_sha3` SHALL equal SHA-3-256 of the canonical serialization of `record`
- **AND** `remote_sha256` SHALL equal SHA-256 of the same canonical serialization

#### Scenario: Shipped records verify against the local chain
- **WHEN** an external auditor reads every shipped record from the immudb DB for one host_id ordered by the key's ordinal
- **THEN** the auditor SHALL be able to recompute each record's `local_sha3` and check its `prev_hash` against the preceding ordinal's `local_sha3` whenever that ordinal was also shipped
- **AND** a gap between shipped ordinals SHALL be detectable from the keys; records not shipped because of exclusion, overflow or a disabled period, including the excluded records that follow every successful export, remain only in the local audit log

### Requirement: Console monitor surfaces both fingerprints

The `console-monitor-v1` `top` command SHALL render a one-line "audit export" status alongside the existing OTLP status when the exporter is enabled. The line SHALL show the immudb endpoint host (without scheme or port), the latest `tx_id`, and the age of the last successful `VerifiableSet`. When the exporter is in a halted state (proof failure or rollback suspected), the line SHALL render in the alert color scheme.

This requirement applies after `console-monitor-v1` archives. The integration is documented here so a future change archiving `console-monitor-v1` can pick up the binding without re-deriving it.

#### Scenario: Healthy export shown
- **WHEN** the exporter has shipped within the last 60 s and verification succeeded
- **THEN** the `top` header SHALL include a line like `IMMUDB ok tx=12345 last 4s`

#### Scenario: Halted export shown in alert color
- **WHEN** the exporter is halted with `audit_export_proof_failure`
- **THEN** the `top` header SHALL include `IMMUDB HALT proof_failure` in the alert color
