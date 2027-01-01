# Spec Delta

## ADDED Requirements

### Requirement: Shared Zenoh management configuration contract

Management transport enablement, the finite configured endpoint set, shared
authentication/trust references and transport resource/retry limits SHALL be
declared in the existing typed management configuration and represented in
`/data/mgmt/zenoh.toml`. The file SHALL retain its declared 0640 maximum
permission boundary. This change SHALL supply the shared typed trust and
credential fields missing from the existing scaffold; admin and telemetry SHALL
reuse those fields. Telemetry SHALL NOT introduce an independent credential
configuration or a bypassing configuration source. Unsupported credential modes
SHALL be rejected explicitly, never accepted as inactive security settings.
Metric cadence SHALL remain in `/data/mgmt/policy.toml`
under the existing `metrics.<key>` fields.

Conservative defaults SHALL leave external management transport disabled until
explicitly enabled. Enabled configuration SHALL require an explicit direct-admin
listen endpoint, at least one configured telemetry-router endpoint and sufficient
shared trust configuration to enforce the transport policy. Live enablement
SHALL validate the effective configuration, not merely pending-reboot values.
No configuration SHALL enable automatic discovery,
unauthenticated fallback or an unbounded frame, queue, connection deadline or
retry rate. Cross-field validation SHALL reject limits that cannot accommodate a
supported audit-fingerprint publication or permit a single publication to bypass
the total retained-payload budget.

#### Scenario: Conservative first boot

- **WHEN** initial management configuration is created
- **THEN** external management transport SHALL be disabled
- **AND** no implicit endpoint or discovery behavior SHALL cause outbound management traffic

#### Scenario: Enabled without a required endpoint role or trust

- **WHEN** a configuration write enables management transport without the direct-admin listener, a telemetry-router endpoint or required effective trust settings
- **THEN** validation SHALL reject the write
- **AND** the persisted and effective configuration SHALL remain unchanged

#### Scenario: Pending security fields cannot make live enablement valid

- **WHEN** desired pending-reboot endpoints or credentials would be valid but the effective boot-time configuration is insufficient
- **THEN** a live enablement write SHALL be rejected without activating those pending values
- **AND** the previously persisted pending-reboot changes SHALL remain intact

#### Scenario: Invalid resource budget

- **WHEN** a proposed configuration has zero or unbounded limits, inconsistent frame/publication/queue limits, or a retry policy permitting a busy loop
- **THEN** validation SHALL reject it before transport resources are changed
- **AND** the previous configuration SHALL remain effective

#### Scenario: Unsafe file permissions

- **WHEN** `/data/mgmt/zenoh.toml` has permissions laxer than 0640
- **THEN** the loader SHALL refuse it under the existing corrupt-file policy
- **AND** it SHALL NOT activate external management from that file

### Requirement: Audited transport configuration changes and effective state

Transport configuration changes SHALL pass through the existing typed validation,
atomic persistence, notification and audit lifecycle on every management surface.
Each field SHALL retain an explicit live or boot-time reload classification.
Enablement SHALL be live-reloadable. A rejected write SHALL NOT change effective
transport configuration or partially replace credentials, endpoints or budgets.
Status SHALL distinguish persisted pending-reboot values from the effective
session configuration.

Boot-time fields SHALL retain cumulative desired values across later writes to
the same file. Live disable/re-enable SHALL use the current effective security
and endpoint configuration, not implicitly activate pending-reboot values.

A live security or endpoint change SHALL prevent use of the superseded policy
after the new policy becomes effective; a new destination SHALL be authenticated
before any management payload is transmitted to it. A pending-reboot field SHALL
NOT silently change a running session. Audit records and configuration reads
SHALL use the existing role and secret-redaction boundaries.

#### Scenario: Authorized disable applies live

- **WHEN** Root successfully persists transport enablement as disabled through a supported management surface
- **THEN** the management transport SHALL be notified and complete its bounded disable lifecycle
- **AND** a redacted configuration-change audit record SHALL identify the authenticated actor and changed field

#### Scenario: Live trust or endpoint change

- **WHEN** an approved live-classified endpoint or trust change becomes effective
- **THEN** the session SHALL stop using the superseded destination or trust policy
- **AND** it SHALL authenticate the new configured peer before sending further management payloads

#### Scenario: Boot-time transport field changed

- **WHEN** a boot-classified transport field is successfully updated
- **THEN** the new value SHALL be persisted and reported as pending reboot
- **AND** the active session SHALL continue reporting and using the old effective value until reboot

#### Scenario: Unauthorized transport mutation

- **WHEN** a role without configuration-write authority attempts to change transport enablement, endpoints or trust
- **THEN** the write SHALL be rejected before changing persisted or effective configuration
- **AND** existing authorization and denied-action audit policy SHALL remain in force
