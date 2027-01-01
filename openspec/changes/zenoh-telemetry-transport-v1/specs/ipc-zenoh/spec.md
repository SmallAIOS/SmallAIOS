# Spec Delta

## MODIFIED Requirements

### Requirement: Admin and metrics keyspace registration

The Zenoh subsystem SHALL register the keyspaces `smallaios/admin/**`
(request/response queryables) and `smallaios/metrics/**` (publications) on enabled
session startup. The keyspaces SHALL be served by the `mgmt` crate's
`Mgmt::serve(&Session)` entry point that `container/` invokes during boot.
Both keyspaces SHALL share one typed transport/credential configuration and
PQC security policy. This change SHALL implement that shared transport and
configuration where only scaffolding exists; it SHALL NOT require an independent
telemetry-only TLS or PSK configuration.

The container SHALL use the explicitly configured shared management session;
it SHALL NOT create an independently configured telemetry security domain.
One session lifecycle SHALL own direct authenticated admin links and configured
telemetry router links. Admin requests SHALL be accepted only on directly
authenticated client links; router-forwarded requests SHALL NOT acquire the
router's identity as their originating client. Whole-session readiness SHALL
require the direct-admin service, required authenticated telemetry route and
successful local registration of both keyspaces. Partial registration or a
disconnected route SHALL NOT be reported as full readiness. Admin requests SHALL
remain subject to the existing bearer-token, role, expiry and authenticated
peer-binding checks, including
requests received during startup or reconnect.

#### Scenario: Keyspaces visible after boot

- **WHEN** the enabled management session has finished initialization
- **THEN** a directly authenticated admin peer SHALL see queryables under `smallaios/admin/*` and be able to subscribe to `smallaios/metrics/*`
- **AND** an external subscriber on the configured telemetry route SHALL receive publications under `smallaios/metrics/*`
- **AND** the telemetry route SHALL NOT expose usable routed admin operations

#### Scenario: Partial registration is not ready

- **WHEN** authenticated transport connects but either management keyspace cannot be registered
- **THEN** status SHALL report initialization failure rather than a ready management session
- **AND** any partially exposed admin request path SHALL continue enforcing all authentication and authorization checks

#### Scenario: Both surfaces use the same security policy

- **WHEN** an operator enables the configured management session
- **THEN** direct admin and routed metrics links SHALL use the shared configured endpoint set and security policy
- **AND** enabling metrics SHALL NOT require separate telemetry credentials or weaker trust settings

#### Scenario: Router outage leaves authenticated local administration available

- **WHEN** the telemetry router is unavailable but a direct admin link remains authenticated
- **THEN** existing authorized admin operations SHALL remain usable on that direct link
- **AND** status SHALL report telemetry disconnected and overall readiness degraded
- **AND** recovering the router link SHALL NOT substitute its identity for, or invalidate solely by reconnecting, the direct admin peer

## ADDED Requirements

### Requirement: Explicit management session lifecycle

The management transport SHALL be enabled only by explicit typed configuration.
Disabled startup SHALL create no management network session, listener,
publication queue or reconnect activity, and SHALL NOT open transport
credentials or trust material. Reading the bounded management configuration to
determine enablement SHALL be permitted. Endpoints SHALL be limited to the
configured set; implicit discovery and fallback destinations SHALL be disabled.

An enabled session SHALL expose its current initialization, ready,
disconnected/retrying, failure or disabled state through authenticated local
management status. Connection failure SHALL NOT stop local auditing or inference.
Reconnect attempts SHALL have a nonzero minimum delay and finite capped backoff.
Disable and shutdown SHALL cancel retries, close owned connections and release
pending publication resources within a documented finite deadline. A completed
disable SHALL prevent further management transmissions until re-enabled.

#### Scenario: Disabled startup has no transport side effects

- **WHEN** management transport is disabled at container startup
- **THEN** no management socket, listener, publication queue or retry activity SHALL be created
- **AND** inaccessible credential and trust paths SHALL NOT be opened

#### Scenario: Endpoint unavailable

- **WHEN** all explicitly configured endpoints are unavailable
- **THEN** status SHALL show disconnected/retrying with a sanitized failure reason
- **AND** retry delays SHALL respect the configured minimum and cap
- **AND** local auditing and inference SHALL continue without waiting for the peer
- **AND** the system SHALL NOT discover or contact an unconfigured destination

#### Scenario: Recovery reestablishes authenticated registration

- **WHEN** a configured endpoint becomes available after connection loss
- **THEN** the session SHALL authenticate it again and restore the relevant link declarations before reporting full readiness
- **AND** both management keyspaces SHALL remain registered under the same lifecycle
- **AND** prior transport identity SHALL NOT be assumed valid for a different peer

#### Scenario: Disable while reconnect or publication is pending

- **WHEN** an authorized disable is applied during reconnect or pending publication
- **THEN** the session SHALL finish disabling within its finite shutdown deadline
- **AND** no callback from the old session SHALL transmit or report a successful new publication after disable completes
- **AND** re-enabling SHALL establish a newly authenticated session and sample current telemetry
