## Purpose

Defines how the kernel measures and reports the Orin's temperature and what it does when the board is hot or the temperature is not known.

## ADDED Requirements

### Requirement: Temperature read every second
The kernel SHALL read the chip's hottest-point temperature about once a second, outside interrupt handlers, both when idle and at inference operator boundaries. It SHALL show the temperature with the fan state on the serial heartbeat line.

#### Scenario: Idle board
- **WHEN** the kernel is idle on the board
- **THEN** each heartbeat shows the temperature to a tenth of a degree and the fan state

#### Scenario: Inference running
- **WHEN** inference runs and a second has passed since the last reading
- **THEN** the next operator boundary takes a reading before the next operator starts

#### Scenario: BPMP silent
- **WHEN** the BPMP does not answer
- **THEN** a reading attempt, including the channel reset, takes no more than 100 ms and no timer tick is lost

### Requirement: Unknown is never shown as a number
A reading SHALL be either a known value with its time or unknown with a reason. A timeout, an error, or a value outside -40 to 125 °C SHALL make the state unknown at once, and a known value SHALL become unknown when it is more than 3 seconds old. Every output SHALL show the same state. Zero or an old value SHALL NOT be shown as current.

#### Scenario: Reading fails
- **WHEN** a request times out or returns an error
- **THEN** the next heartbeat and any telemetry show "unknown" with the reason

#### Scenario: Impossible value
- **WHEN** the reply is 200 °C
- **THEN** the state is unknown and that value does not count toward a power-off

### Requirement: Action before the firmware limits
The kernel SHALL refuse new inference work at 85.0 °C or more, stop current work at the next operator boundary at 95.0 °C or more, and power off after 3 known readings of 100.0 °C or more with no known lower reading between them. A failed reading SHALL NOT reset that count.

#### Scenario: Warm
- **WHEN** the temperature reaches 85.0 °C
- **THEN** new inference work is refused with a reason and a warning is printed

#### Scenario: Hot
- **WHEN** the temperature reaches 95.0 °C during inference
- **THEN** inference stops at the next operator boundary and reports that heat stopped it

#### Scenario: Critical
- **WHEN** three readings of 100.0 °C or more arrive with a failed reading among them
- **THEN** the kernel prints the cause and powers off

#### Scenario: One high reading
- **WHEN** one reading is 100.0 °C and the next is 90.0 °C
- **THEN** the count starts again and the board does not power off

### Requirement: Unknown temperature stops work
Measured from the last known reading, the kernel SHALL refuse new work after 3 seconds and stop current work after 30 seconds. At 30 seconds it SHALL also power off if the last known reading was 95.0 °C or more, if there never was a known reading, or if the fan is known not to turn. Otherwise it SHALL stay idle with the fan at full speed.

#### Scenario: Lost while cool
- **WHEN** readings fail for 30 seconds, the last known value was 50 °C and there is no rotation alarm
- **THEN** work is stopped, the board stays on with the fan at full speed, and serial says why

#### Scenario: Lost while hot
- **WHEN** readings fail for 30 seconds and the last known value was 101 °C
- **THEN** the board powers off

#### Scenario: Lost with a stopped fan
- **WHEN** readings fail for 30 seconds and the rotation alarm is active
- **THEN** the board powers off

### Requirement: Work that does not stop
If work has not stopped within 10 seconds of a decision to stop it, or the monitor has not run for 30 seconds, the kernel SHALL power off. The periodic timer interrupt SHALL enforce this using memory only, with no BPMP request, so that a stuck operator cannot prevent it.

#### Scenario: Operator never yields
- **WHEN** an operator never reaches a boundary
- **THEN** the board powers off within 31 seconds of the last monitor run

### Requirement: One rule for resuming
After work was refused or stopped for heat, an unknown temperature or a rotation alarm, the kernel SHALL accept work again only when a known reading is below 80.0 °C and no rotation alarm is active. Stopped inference SHALL be reported as failed and SHALL NOT resume by itself.

#### Scenario: Cooling down
- **WHEN** work was stopped at 95 °C and the temperature falls to 82 °C
- **THEN** new work is still refused

#### Scenario: Readings return
- **WHEN** a known reading of 79.9 °C arrives after an unknown period and the fan turns
- **THEN** new work is accepted

### Requirement: Firmware protection left alone
The kernel SHALL NOT change or disable the firmware's temperature limits, and tests SHALL NOT heat the board to them on purpose.

#### Scenario: Load test
- **WHEN** a load test on the board reaches 90 °C
- **THEN** the test stops the load
