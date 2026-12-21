# Spec Delta

## ADDED Requirements

### Requirement: Dual fingerprint network publication

While the management Zenoh session is ready, each externally published `smallaios/metrics/audit_fingerprint` payload SHALL carry the `immudb_state` of the same coherent snapshot as its `hex_fingerprint` and `record_count`. It SHALL be `null` without the `audit-export` feature, while export is disabled, or before the exporter generation saves a verified state. A newly visible verified state SHALL make the fingerprint due without another audit append. `mgmt` SHALL NOT depend on `audit-export`.

#### Scenario: External subscriber observes the verified state

- **WHEN** a build with management Zenoh and `audit-export` has verified, saved and locally audited a `VerifiableSet` reply while the session is ready
- **THEN** an independent external subscriber SHALL receive an `audit_fingerprint` payload whose `immudb_state.tx_id` equals the saved state's transaction ID
- **AND** its `hex_fingerprint` and `record_count` SHALL include the matching `immudb_state` audit record or a later durable state

#### Scenario: State becomes visible after its audit record flushed

- **WHEN** a verified state becomes visible after its `immudb_state` audit record was flushed and no later audit record is appended
- **THEN** the next eligible publication SHALL carry that state
- **AND** no publication SHALL pair that record's chain head with an older `immudb_state`

#### Scenario: No exporter state publishes null

- **WHEN** `audit-export` is not built, export is disabled, or the current exporter generation has not saved a verified state
- **THEN** external `audit_fingerprint` payloads SHALL contain `immudb_state: null`
- **AND** the existing `ts`, `hex_fingerprint` and `record_count` meanings SHALL be unchanged

#### Scenario: Disable withdraws the remote state

- **WHEN** export is disabled after a verified state was published
- **THEN** later payloads SHALL contain `immudb_state: null`
- **AND** a late reply from the disabled generation SHALL NOT cause a remote state to be published
