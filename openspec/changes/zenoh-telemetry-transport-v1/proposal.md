# Proposal

## Why

The management telemetry publisher currently ends at a transport callback, and
the container's Zenoh dataflow path is explicitly in-process; neither proves
delivery to an external Zenoh subscriber. A real, authenticated transport is
needed to publish the audit fingerprint, including the `immudb_state` binding
moved here from `verifiable-audit-log-v1` task 9.2, without mistaking an
in-memory snapshot for network delivery.

## What Changes

- Implement a production Zenoh session and publication adapter for the container,
  with interoperability tested against an independently pinned upstream router
  and subscriber. Select the supported protocol profile in the design; do not
  treat the current simplified `ipc::tcp_transport` framing as interoperability
  evidence.
- Implement the missing shared native TLS/PQC transport and typed credential
  configuration rather than assuming the IPC TLS scaffold is production-ready.
  This scope expansion was explicitly approved by the user. Direct admin peers
  must be authenticated by a real TLS handshake before account login; telemetry
  may traverse a configured router under the same security policy. No third-party
  production Zenoh or TLS client is introduced.
- Clarify the user-approved Ed25519 exclusion as applying to legacy management
  tokens, not TLS certificates. Use Ed25519 certificates for mutual TLS only
  after hardening private-key operations and secret-memory handling. Certificate
  authentication remains classical; mandatory hybrid key exchange and
  authenticated admin peer binding remain unchanged.
- Connect the existing `TelemetryPublisher` / `PublishSink` boundary to that
  session, with a real audit-ring fingerprint source. Preserve the existing JSON
  keyspaces and additive-schema rule; do not use `StubMetricsSource` as evidence
  of production data collection. The transport must support the existing metric
  keys, but this change does not claim unrelated CPU, memory or inference
  collectors are implemented merely because their payloads can be sent.
- Define explicit enablement, configured endpoints, authenticated peer/trust
  policy, startup, reconnect and shutdown behavior through the typed management
  configuration and `/data/mgmt/zenoh.toml`. Reuse the existing permission,
  validation, audited-write and reload lifecycle. Do not silently introduce
  discovery, new destinations, unauthenticated fallback or independent settings
  outside the management configuration model.
- Bound frames, queued publications and retry work; keep network I/O off the
  audit producer's path. Preserve a latest-fingerprint retry obligation after a
  failed send, and make connection/publication failures observable without
  logging credentials. Define disconnect, disable/re-enable and stale-state
  semantics before implementation.
- Preserve TLS 1.3, hybrid X25519+ML-KEM-768, AES-256-GCM and management
  authentication requirements. One lifecycle owns joint admin/metrics
  registration, direct authenticated admin links and routed telemetry links.
  A router's identity or sender-supplied source metadata must never substitute
  for an admin client's authenticated origin. Whole-session readiness and
  individual link availability must be reported separately.
- Complete the shared configuration ownership needed for this transport,
  including cumulative pending-reboot values and a durable audit boundary before
  network activation. Reuse one local audit-ring owner, publish only a coherent
  successfully flushed fingerprint, and keep generic management independent of
  the optional audit-export crate.
- Add external-subscriber tests covering real audit-chain updates, payload
  compatibility, connection loss and recovery, bounded overload, invalid trust,
  disabled startup and orderly shutdown. A local capturing sink is unit-test
  evidence, not the interoperability acceptance test.

This change supplies the network transport seam independently of immudb. The
optional `immudb_state` schema (audit task 9.1) and the in-process verified-state
snapshot (audit task 9.2) are implemented in `verifiable-audit-log-v1`. On
2026-12-20 the user approved moving their network publication here (audit design
D25): this change publishes that snapshot and proves it with an external
subscriber. `verifiable-audit-log-v1` archives first, so no change waits on the
other. Generic management still does not depend on the audit-export crate; the
container supplies the binding.

## Capabilities

### New Capabilities

None. Reuse the existing IPC and management telemetry capabilities.

### Modified Capabilities

- `ipc-messaging`: Specify the supported external Zenoh wire profile and bounded,
  authenticated transport behavior, with independent interoperability evidence.
- `ipc-zenoh`: Specify production session ownership, startup/registration and
  reconnect/shutdown behavior while preserving admin peer-binding guarantees.
- `mgmt-zenoh-telemetry`: Specify actual external publication, a real audit-chain
  source and observable bounded failure/recovery semantics without changing the
  established payload fields or cadence rules.
- `mgmt-config-layout`: Complete the endpoint/enablement/trust configuration
  contract in the existing management file and retain its permission boundary.
- `mgmt-config-model`: Preserve cumulative desired configuration separately from
  effective boot-time values and prevent transport activation before its
  configuration change has been durably audited.
- `mgmt-zenoh-admin`: Scope the optional legacy Ed25519 feature's exclusion to
  management-token code without excluding independently required TLS certificate
  authentication.
- `audit-export-fingerprint-cross-binding`: Add external publication of the
  audit-fingerprint snapshot with its `immudb_state` binding. The capability is
  created when `verifiable-audit-log-v1` archives, which is expected first.

## Impact

- Affected integration: `container/` boot/shutdown and management runtime,
  `mgmt/src/surface_zenoh/telemetry/`, typed configuration/loader code, and the
  `ipc/` transport boundary, and native TLS client/server authentication. Reuse
  existing networking/security components only after their missing authentication,
  certificate-validation and long-lived-session behavior is implemented and
  verified; maintain the acyclic crate layering. In builds with `audit-export`,
  `container/src/audit_export_runtime/` also exposes the current exporter
  generation's verified-state snapshot to the audit-fingerprint source, and the
  `immudb_state` acceptance test needs a disposable pinned immudb `v1.11.0`
  fixture alongside the Zenoh one.
- Preserve the clean-room Rust and `no_std` core boundaries. The design must
  identify any required transport/library change explicitly rather than quietly
  adding a third-party production client or weakening cryptographic policy.
  Upstream tools may serve as isolated test oracles.
- Operator-visible additions are explicit transport configuration, status and
  recovery documentation. Existing field names and file permissions are not
  repurposed. Exact defaults, reload classifications and resource budgets are
  design decisions still to be reviewed.
- Add a pinned local/CI interoperability fixture with disposable credentials and
  owned cleanup. No production endpoint is contacted by qualification tests.
- Out of scope: new remote-administration verbs, OTLP/syslog export, project
  usage telemetry, inference-bus protocol expansion, and bare-metal driver
  bring-up. Existing requirements for those paths remain unchanged; this
  proposal does not mark their implementation complete.
