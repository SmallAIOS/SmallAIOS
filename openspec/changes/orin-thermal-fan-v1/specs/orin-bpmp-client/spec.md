## Purpose

Defines how the kernel talks to the Tegra234 power controller (BPMP), which owns the clocks and temperature sensors, without ever hanging, confusing it, or trusting state left by the firmware.

## ADDED Requirements

### Requirement: Addresses checked before use
Before its first access to each BPMP, doorbell, fan or speed-signal page, the kernel SHALL confirm that the page is mapped to its own address as writable Device memory and SHALL announce the access on serial. It SHALL compute the doorbell address from the hardware's own description and refuse a result outside the doorbell block.

#### Scenario: Page not usable
- **WHEN** a page is unmapped, read-only, mapped elsewhere or not Device memory
- **THEN** the kernel does not access it and prints which page and why

#### Scenario: Wrong machine
- **WHEN** the kernel boots on a machine that is not a Tegra234
- **THEN** none of these addresses is accessed

### Requirement: Every request ends within a time limit
Each request SHALL end with a reply, an error or a timeout within a fixed limit. The channel handshake SHALL have a limit too. Requests SHALL be made one at a time and never from an interrupt handler.

#### Scenario: BPMP silent
- **WHEN** the BPMP never answers
- **THEN** the request returns a timeout within its limit and the kernel goes on

#### Scenario: Interrupts during a wait
- **WHEN** timer interrupts arrive while a request is waiting
- **THEN** they are handled and the tick count stays correct

### Requirement: Channel reset before use and after a timeout
The kernel SHALL reset the message channel before its first request and after every timeout, and SHALL NOT rely on the state or counters the firmware left. No request SHALL be sent until a reset has completed; a reset that times out SHALL return an error. A late reply SHALL NOT be taken as the answer to a later request.

#### Scenario: Leftover firmware state
- **WHEN** the channel holds non-zero counters or an unread reply at takeover
- **THEN** the reset completes and the first request receives its own answer

#### Scenario: Late reply
- **WHEN** a reply arrives after its request timed out
- **THEN** it is discarded and the next request receives its own answer

#### Scenario: Reset times out
- **WHEN** the BPMP does not complete the reset within its limit
- **THEN** the caller gets an error, nothing else is sent, and the next attempt starts with a new reset

### Requirement: Only permitted requests
The client SHALL send only the message types, clocks, resets and temperature zones on a fixed list, and SHALL reject any other before writing to shared memory.

#### Scenario: Unlisted clock
- **WHEN** kernel code asks to change a clock that is not on the list
- **THEN** the request is refused and nothing is sent

### Requirement: Replies treated as untrusted
The client SHALL check the error code and range of every reply before using its contents.

#### Scenario: Error reply
- **WHEN** the BPMP answers with a non-zero error code
- **THEN** the caller receives that error and no value
