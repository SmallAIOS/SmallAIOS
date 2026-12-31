# Spec Delta

## Purpose

States how the clock of the Orin's GPU and the rate of its memory are raised above what the board chooses by itself: after a power measurement, one change in an attended run, with a limit and a way back, and with nothing that outlasts a power cut.

## ADDED Requirements

### Requirement: Power is measured before any rate is raised
No rate stage SHALL run before the power of the present load was measured at the board's supply and recorded in the repository: idle, the CPU's answer, the GPU's answer, and a minute of steady launches.

#### Scenario: No measurement recorded
- **WHEN** the repository holds no power figure for the stage before a rate stage
- **THEN** the image does not offer that rate stage

#### Scenario: Measured load above the plan
- **WHEN** the present load draws more than the plan's limit
- **THEN** no rate stage is run, and the record says so

### Requirement: One change in a run, chosen by the person at the board
A rate stage SHALL change one rate. It SHALL run only when a file on the stick names it, with a person present who can cut the power. Without the file the kernel SHALL ask for no rate.

#### Scenario: File absent
- **WHEN** the stick has no line for a rate stage
- **THEN** the rates are those the board chose by itself, as before this change

#### Scenario: Two rates named
- **WHEN** the file names a memory rate and a GPU clock that both differ from the stage before
- **THEN** neither is asked for, and serial says why

### Requirement: Only listed rates are asked for
The kernel SHALL send only rates from a list in the image, each with a recorded source: for the memory 2133 and 3199 MHz, for the GPU's core clock 408, 612 and 918 MHz. It SHALL never ask for 1173 MHz. A refusal by the power controller SHALL end the stage and SHALL NOT be asked again.

#### Scenario: Rate not on the list
- **WHEN** the file names a rate that is not on the list
- **THEN** nothing is sent

#### Scenario: Refused
- **WHEN** the power controller refuses a request
- **THEN** the stage ends with the answer's words on serial, and work goes on only at the rates before

### Requirement: A stage begins with a short burst and has limits
A rate stage SHALL begin with load of at most 10 seconds, after which it waits for the person at the board. The stage SHALL end itself when the chip reaches 85 °C. The limit at the supply SHALL be stated in the stage's record together with the reading of the burst.

#### Scenario: Burst above the limit
- **WHEN** the reading during the burst is above the plan's limit
- **THEN** the person cuts the power, and the stage is recorded as not run

#### Scenario: Hot chip
- **WHEN** the chip reaches 85 °C during a rate stage
- **THEN** launches stop, the fan is at full speed, and serial names the temperature and the rates

### Requirement: The limit protects the supply and the module
The limit of a rate stage SHALL be no higher than the plan's limit for the supply, and SHALL keep the module's input within its rating. Until the share of the rest of the board was measured, the whole reading at the supply SHALL be counted as the module's. At its end a stage SHALL ask for the rate before.

#### Scenario: Share of the rest not measured
- **WHEN** no measurement says how much of the reading is the carrier's, the fan's and the stick's
- **THEN** the limit at the supply is the module's rating alone

#### Scenario: Reading near the plan's limit
- **WHEN** a stage's reading is above 32 W and at or below its limit
- **THEN** the stage may finish, and no further rate stage is run

#### Scenario: Stage ends
- **WHEN** a rate stage ends, passed or failed, and the power controller still answers
- **THEN** the rate before is asked for, and serial shows the rates reported after it

### Requirement: The rate seen is the rate recorded
After each request and after each answer the kernel SHALL print the rates that the power controller reports. A speed SHALL be recorded for the rates seen, not for the rates asked for.

#### Scenario: Request not held
- **WHEN** the memory rate seen after an answer is not the one asked for
- **THEN** the record holds the rate seen, and the stage is not called by the rate asked for

#### Scenario: Answer and reading rate disagree
- **WHEN** the power controller reports the rate asked for, and the kernels read no faster than at the rate before
- **THEN** the record says that the rate is not confirmed, and no speed is recorded for it

### Requirement: Nothing outlasts a power cut
A rate stage SHALL write nothing that the board keeps without power: no fuse, no firmware, no stored setting. The first cold start after a rate stage SHALL show the rates of a start before it.

#### Scenario: Cold start after a stage
- **WHEN** the board starts cold without a line for a rate stage
- **THEN** serial shows the GPU's core clock and the memory rate that a start before the stage showed

### Requirement: The answer is checked at every rate
At each rate stage the recorded question SHALL give the reference tokens, and every result of the GPU SHALL be compared in a second pass.

#### Scenario: Wrong result at a higher rate
- **WHEN** one result of the compared pass is wrong at a rate stage
- **THEN** the stage fails, the board switches off, and the next run is at the rates before
