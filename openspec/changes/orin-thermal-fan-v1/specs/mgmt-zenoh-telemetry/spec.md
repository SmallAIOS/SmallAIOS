## ADDED Requirements

### Requirement: Thermal metric
On builds that have both telemetry and thermal monitoring, the kernel SHALL publish `smallaios/metrics/thermal` as JSON. An unknown temperature SHALL be `null`, never a number. The key SHALL follow the same cadence rules as the other metrics, with its interval in the policy field `metrics.thermal_interval_ms` (default 1000).

#### Scenario: Known temperature
- **WHEN** a client subscribes and the last reading is 48.5 °C
- **THEN** the payload has state `known` and `temperature_millicelsius` 48500

#### Scenario: Unknown temperature
- **WHEN** the thermal monitor's state is unknown
- **THEN** the payload has state `unknown`, `temperature_millicelsius` `null` and a reason

#### Scenario: Build without thermal monitoring
- **WHEN** the build has no thermal monitoring, such as the container
- **THEN** the key is not published

### Requirement: Thermal metric fields
Every payload SHALL hold all of `ts`, `state`, `temperature_millicelsius`, `reason`, `fan_duty_pct`, `fan_rpm`, `action` (`normal`, `refuse-new`, `stop-work` or `power-off`) and `action_reason`; a field without a value SHALL be `null`. The documentation SHALL say that `fan_rpm` only tells whether the fan turns, because the signal is known to show speeds that are too high.

#### Scenario: Speed not measured
- **WHEN** the fan's speed signal cannot be read
- **THEN** `fan_rpm` is `null`

#### Scenario: Work stopped by heat
- **WHEN** work was stopped at 95 °C
- **THEN** `action` is `stop-work` and `action_reason` is `too-hot`
