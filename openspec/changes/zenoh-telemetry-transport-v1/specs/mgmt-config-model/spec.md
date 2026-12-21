# Spec Delta

## ADDED Requirements

### Requirement: Cumulative desired and effective transport configuration

The shared management configuration owner SHALL preserve a cumulative desired
configuration for persistence separately from its effective boot-time field
values. Every supported management surface SHALL read the same effective values
and the same pending-reboot differences. A later write to the same configuration
file SHALL NOT erase an earlier successfully persisted pending-reboot change.
Live enablement changes SHALL NOT implicitly apply pending-reboot security,
credential, endpoint or resource-budget values.

#### Scenario: Two pending boot changes survive a live write

- **WHEN** Root successfully changes two boot-time transport fields and then changes live enablement in the same file
- **THEN** the persisted file SHALL retain both desired boot-time changes and the new enablement value
- **AND** the active session SHALL retain the old effective boot-time fields until reboot
- **AND** every management surface SHALL report the same two pending-reboot differences

#### Scenario: Rejected later write preserves earlier pending change

- **WHEN** a boot-time field already has a successfully persisted pending value and a later write fails validation
- **THEN** neither the persisted pending value nor any effective field SHALL change
- **AND** the earlier pending-reboot difference SHALL remain visible

### Requirement: Durable audit gate before transport configuration activation

All management surfaces SHALL use one configuration owner and the existing
parse, validation, atomic persistence, notification and audit lifecycle. For
transport changes, successful notification enqueue SHALL NOT by itself authorize
network activation: activation and a successful administrative acknowledgement
SHALL wait until the corresponding redacted configuration audit record has been
successfully flushed. A subscriber notification SHALL NOT bypass that gate.

Configuration replacement and audit append are distinct durable operations. If
configuration persistence succeeds but the required audit append or flush fails,
the operation SHALL report a persisted-but-not-activated failure, expose the
effective/desired distinction and prevent external transport activation. It SHALL
NOT claim that the file was rolled back or that the requested configuration is
fully active. Credentials SHALL remain redacted from the failure report and audit
metadata.

Startup SHALL reconcile the selected persisted transport configuration with the
effective startup state and durably audit its adoption before activating any
external management link. This startup adoption SHALL NOT be represented as a
successful acknowledgement of an earlier failed configuration operation. If the
configuration cannot be validated or its adoption cannot be durably audited,
transport activation SHALL remain blocked.

#### Scenario: Successful audited enablement

- **WHEN** Root enables the transport and configuration persistence, notification enqueue and audit flush succeed
- **THEN** activation SHALL proceed only after the durable audit gate succeeds
- **AND** the originating surface SHALL report success with the same effective configuration visible on all surfaces

#### Scenario: Post-persistence audit failure

- **WHEN** the new configuration has been atomically persisted but its audit append or flush fails
- **THEN** the management response SHALL report that persistence succeeded without successful activation
- **AND** no queued notification SHALL activate the changed transport configuration
- **AND** local status SHALL distinguish the persisted desired values from the unactivated effective values

#### Scenario: Notification cannot race ahead of audit durability

- **WHEN** a notification is queued while its required audit flush remains incomplete
- **THEN** transport subscribers SHALL wait for the durable audit result before acting
- **AND** a failed result SHALL leave the activation gate closed

#### Scenario: Restart after persistence succeeds but audit fails

- **WHEN** the process restarts with a changed transport configuration whose earlier post-persistence audit failed or never completed
- **THEN** startup SHALL validate and reconcile the selected configuration and durably record its adoption before activating it
- **AND** if validation or the startup audit flush fails, no external management link SHALL be activated
- **AND** startup SHALL NOT claim that the earlier administrative operation succeeded
