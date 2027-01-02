# Spec Delta

## Purpose

Rules for every session with the KR260, so that no test can change the board permanently, overheat it or run without a person present.

## ADDED Requirements

### Requirement: Nothing permanent
No script, program or person in this change SHALL write eFuses, key memory, boot flash, SD card or the settings of the module's power supplies. Everything SHALL be gone after power-off.

#### Scenario: Forbidden command in a script
- **WHEN** a load script contains a command for flash, eFuses or key memory
- **THEN** a check in CI fails and names the line

#### Scenario: Board unchanged
- **WHEN** the board is switched off after a session, its SD card put back, and switched on again
- **THEN** it starts its own system as before the session

### Requirement: No running system is reset
The SD card with the board's own system SHALL be out of the board whenever a design is loaded or the ARM side is reset through JTAG. The board's own system SHALL be shut down cleanly before the power is cut or the card is taken out.

#### Scenario: Start of a load
- **WHEN** the load script is about to reset the ARM side
- **THEN** it asks whether the card is out and the boot firmware is stopped at its prompt, and ends without a yes to both

#### Scenario: Board's own system was running
- **WHEN** the board's own system has been started for a check
- **THEN** it is shut down and the power is off before the card is taken out

### Requirement: Attended only
Every run on the board SHALL have a person beside it who can cut the power. No remote access, scheduled run or automatic restart SHALL exist.

#### Scenario: Start of a run
- **WHEN** the load script starts
- **THEN** it asks for a typed confirmation at the terminal and does not run without one

### Requirement: Temperature is watched from outside the kernel
A program on the ARM side SHALL print the chip temperature once a second, and SHALL put the RISC-V side into reset at 80 °C or when it cannot read the sensor for three seconds.

#### Scenario: Stop limit
- **WHEN** a test build lowers the limit below the present temperature
- **THEN** the RISC-V side is in reset within two seconds and the reason is on serial

#### Scenario: Kernel hangs
- **WHEN** the RISC-V kernel does not answer
- **THEN** temperature lines go on

### Requirement: Fan at full speed
Every design loaded SHALL drive the fan at full speed. The fan SHALL be seen turning with the design loaded before a run longer than a minute.

#### Scenario: Fan stands still
- **WHEN** the person present sees no turning fan after loading
- **THEN** the power is cut and the finding recorded before the next try

### Requirement: Power is recorded
Each session SHALL record the power at the socket before loading, at rest and under load, and SHALL end if it exceeds a limit written down beforehand.

#### Scenario: Unexpected power
- **WHEN** the meter shows more than the limit
- **THEN** the power is cut and no run follows before the cause is known
