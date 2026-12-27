## ADDED Requirements

### Requirement: Thermal metric
On builds that have both telemetry and thermal monitoring, the kernel SHALL publish `smallaios/metrics/thermal` as JSON with the reading's time, state (`known` or `unknown`), temperature in thousandths of a degree Celsius, reason when unknown, fan duty, fan speed when available, and the current limit action. An unknown temperature SHALL be `null`, never a number. The key SHALL follow the same cadence rules as the other metrics.

#### Scenario: Known temperature
- **WHEN** a client subscribes and the last reading is 48.5 °C
- **THEN** the payload has state `known` and temperature 48500

#### Scenario: Unknown temperature
- **WHEN** the thermal monitor's state is unknown
- **THEN** the payload has state `unknown`, a `null` temperature and a reason

#### Scenario: Build without thermal monitoring
- **WHEN** the build has no thermal monitoring, such as the container
- **THEN** the key is not published
