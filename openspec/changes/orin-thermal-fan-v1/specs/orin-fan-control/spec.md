## Purpose

Defines how the kernel starts the Orin's cooling fan, keeps it at a safe speed when anything goes wrong, confirms that it turns, and powers the board off when it cannot be cooled.

## ADDED Requirements

### Requirement: Fan at full speed early in boot
On a Tegra234, after leaving UEFI, the kernel SHALL start the fan at full speed as soon as its exception handlers work, before it sets up models or accepts any work. It SHALL mark the fan as ready only after the clock was enabled, its rate read back as plausible, and the control register read back as written.

#### Scenario: Normal boot
- **WHEN** the board boots normally
- **THEN** the fan is visibly at full speed within 2 seconds of the kernel leaving UEFI, and serial reports the clock rate and duty

#### Scenario: Register does not read back
- **WHEN** the control register reads back a different value
- **THEN** the fan is not marked ready and the kernel follows the "board that cannot be cooled" rule

### Requirement: Board that cannot be cooled
After leaving UEFI, if the fan cannot be started, the exception handlers cannot be installed, or the periodic timer does not start, the kernel SHALL accept no inference work and SHALL power off after an announced 60-second countdown. The countdown SHALL use the hardware counter, not the periodic timer. While the fan is the cause, the kernel SHALL retry starting it, and success SHALL cancel the countdown.

#### Scenario: BPMP silent at boot
- **WHEN** the BPMP never answers during boot
- **THEN** the fan registers are never accessed, a countdown is printed, and the board powers off

#### Scenario: BPMP slow at boot
- **WHEN** the first request times out and a retry during the countdown succeeds
- **THEN** the fan starts, the countdown is cancelled and boot goes on

#### Scenario: Kernel stays at EL2
- **WHEN** the kernel has left UEFI but refuses to move to EL1
- **THEN** it accepts no work, says why, and powers off after the countdown

#### Scenario: Timer does not start
- **WHEN** the fan runs but the periodic timer does not start
- **THEN** the fan stays at full speed, no work is accepted, and the board powers off after the countdown

### Requirement: Firmware still in charge
While the kernel runs without having left UEFI, it SHALL NOT access the BPMP channel or the fan, SHALL accept no inference work, and SHALL say so on serial.

#### Scenario: Console not usable, UEFI kept
- **WHEN** the kernel stays inside UEFI because its own console is not usable
- **THEN** no BPMP or fan access is made and no work is accepted

### Requirement: Fatal errors leave the board cooled or off
A panic or fatal fault with the fan ready SHALL set the fan to full speed with one register write and no BPMP request. With the fan not ready, it SHALL NOT access the fan registers and SHALL power the board off after a delay of at most 10 seconds, measured on the hardware counter. The order SHALL be: serial report, fan, power-off or sleep, and last any other output.

#### Scenario: Panic after the fan started
- **WHEN** the kernel panics or takes a fatal fault with the fan ready
- **THEN** the cause is on serial and the fan is at full speed before the core sleeps

#### Scenario: Fault before the fan started
- **WHEN** a fatal fault after leaving UEFI happens before the fan is ready
- **THEN** the cause is on serial, the fan registers are not accessed, and the board powers off

### Requirement: Doubt means full speed
Once the fan is ready, any unknown temperature, failed request or missing rotation SHALL leave or set the fan at full speed.

#### Scenario: BPMP lost later
- **WHEN** the BPMP stops answering after the fan was started
- **THEN** the fan stays at full speed

### Requirement: One bounded power-off path
Every power-off the kernel starts for safety SHALL follow one path: refuse work, set the fan to full speed if ready, try to write an audit record for at most 1 second, then ask the firmware to switch off. If that call returns, the kernel SHALL print the failure and keep refusing work until the next boot, and SHALL go on monitoring where it still can.

#### Scenario: Audit log stuck
- **WHEN** the audit record cannot be written within 1 second
- **THEN** the power-off goes ahead without it

#### Scenario: Power-off call returns
- **WHEN** the firmware call returns
- **THEN** the failure is printed, no work is accepted, and a fan that was running stays at full speed

### Requirement: No reduced speed
The kernel SHALL run the fan at full speed at every temperature. A later change MAY allow less only with a hardware watchdog that covers a hung kernel.

#### Scenario: Cold board
- **WHEN** the board is at 30 °C
- **THEN** the fan runs at full speed

### Requirement: Rotation check
Where the speed signal is usable, the kernel SHALL report no rotation for 5 seconds as an alarm that stops inference work, and SHALL clear it after 5 seconds of rotation. Where it is not usable, the fan state SHALL read "rotation not checked". Under load the check runs at operator boundaries only, so the alarm may come one operator later. The check SHALL NOT delay or prevent starting the fan.

#### Scenario: Fan blocked or unplugged
- **WHEN** the fan does not turn for 5 seconds
- **THEN** an alarm is printed, new work is refused and current work stops

#### Scenario: Long operators
- **WHEN** the fan stops while a model with operators of 9 seconds runs
- **THEN** the alarm comes at the first operator boundary that is at least 5 seconds after the last sign of rotation

#### Scenario: Fan stops on a hot chip
- **WHEN** the fan stops while work is already stopped for heat
- **THEN** the fan alarm is printed all the same

#### Scenario: Speed signal not usable
- **WHEN** the speed signal's page cannot be mapped, or its clock or register does not answer
- **THEN** the fan still runs at full speed and its state reads "rotation not checked"

### Requirement: Cooling control can be left out for contained use
A build setting for contained operation SHALL leave out all fan, BPMP and board power-off code. Such a build SHALL accept no temperature of its own making; it reports the temperature as unknown unless the trusted side supplies one, and accepts no inference work while it is unknown. Such a build SHALL NOT leave UEFI when nothing more privileged runs above it, because UEFI would stop the fan and nobody could start it again.

#### Scenario: Contained build inspected
- **WHEN** CI inspects an image built with that setting
- **THEN** it contains none of the fan, BPMP or power-off functions

#### Scenario: Contained build started directly on a board
- **WHEN** such a build is started at EL2
- **THEN** it says so and returns to UEFI, which still runs the fan

### Requirement: Remaining hazard is stated
The documentation SHALL state that a hang before the fan starts, or a hang at any time, is not recovered without a hardware watchdog, and SHALL forbid unattended use and use near other equipment until one covers boot and run time.

#### Scenario: Reading the board guide
- **WHEN** someone reads the Orin boot guide
- **THEN** the hazard and the restriction are stated before the run instructions
