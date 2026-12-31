# Spec Delta

## MODIFIED Requirements

### Requirement: fs.overlay.* configuration fields
`mgmt/policy.toml` SHALL expose the following live-reload-able fields when the overlay feature is enabled:

- `fs.overlay.upper_max_bytes` — capacity cap, default 2 GiB. Floor 64 MiB; ceiling = `/data/` partition size − 1 GiB headroom.
- `fs.overlay.require_signed` — boolean, default `true` with verified boot, else `false`. When `true`, upper models need a valid `<name>.sig`.
- `fs.overlay.allow_operator_unhide` — boolean, default `false`. When `true`, `Role::Operator` MAY remove whiteouts via `model_remove(_, 2)`.

All three fields SHALL carry `#[reload("live")]` so changes apply without remount.

#### Scenario: Default cap present in fresh policy
- **WHEN** a fresh `mgmt/policy.toml` is generated
- **THEN** `fs.overlay.upper_max_bytes = 2147483648` SHALL be present
- **AND** `fs.overlay.require_signed` SHALL be `true` in a build with verified boot and `false` otherwise
- **AND** `fs.overlay.allow_operator_unhide = false` SHALL be present

#### Scenario: Cap below floor rejected
- **WHEN** an operator writes `fs.overlay.upper_max_bytes = 33554432` (32 MiB, below 64 MiB floor)
- **THEN** the validator SHALL reject with `-EINVAL`

#### Scenario: Live reload of require_signed
- **WHEN** an operator writes `fs.overlay.require_signed = true`
- **THEN** subsequent `model_load` calls SHALL begin enforcing signed requirement immediately
- **AND** no remount of `/models/` SHALL be required
