# Spec Delta

## Purpose

States how the rates of the Orin's GPU, memory and CPU are raised above what the board chooses by itself. Up to the rates that Linux was measured at on the same board: after reading, one clock in an attended run, in steps, with the module's own sensor looked at and a fall back that needs nobody. Above those rates: only after a power measurement with a meter. In both cases with nothing that outlasts a power cut.

## ADDED Requirements

### Requirement: The target is what Linux ran at
The repository SHALL record the rates of the GPU's core clock, the memory and the CPU, the number of GPU units in use and the number of cores, together with the module's input power and temperature, as measured under Linux on the same board with a named load. These recorded rates are the target. Without a meter's reading the kernel SHALL ask for no rate above the target, and SHALL NOT run more GPU units at a raised clock than Linux had.

#### Scenario: Rate above the target named
- **WHEN** the stage file names a GPU clock above 612 MHz, a memory rate above 2133 MHz or a CPU rate above 1420.8 MHz, and no meter's reading is recorded
- **THEN** nothing is sent, and serial says why

#### Scenario: More GPU units than Linux had
- **WHEN** the GPU would run above 306 MHz with more units switched on than the recorded Linux run had, and no dated owner decision allows it
- **THEN** the stage is not offered

#### Scenario: Boot rate above the target
- **WHEN** the boot firmware leaves the CPU at a higher rate than the target
- **THEN** the stage lowers it to the target, and the record holds both rates

### Requirement: Reading comes before changing
Before any stage that changes a rate, a stage that only reads SHALL have run on the board and been recorded: the present rates, the rates the power controller offers, its table of memory rates, the CPU's limits and present setting, the state of the over-current alarms and the cut-off temperature. That stage SHALL send no request that changes a rate, a state, a limit or a trip.

#### Scenario: Reading stage not recorded
- **WHEN** the repository holds no record of the reading stage
- **THEN** the image offers no stage that changes a rate

#### Scenario: Firmware does not know a question
- **WHEN** the power controller answers that it does not know a message of the reading stage
- **THEN** serial says "not known" for it, and nothing else changes

#### Scenario: Target not offered
- **WHEN** the answers show that the power controller does not offer a target rate
- **THEN** the stage for it is recorded as not reachable, and no higher rate takes its place

### Requirement: The module's own sensor is read on the bare board
The kernel SHALL read voltage and current at the module's input from the module's own sensor, and SHALL write no register of that sensor. A look that fails SHALL count as unknown. If the sensor cannot be read on the bare board, the kernel SHALL raise no rate.

#### Scenario: Sensor answers
- **WHEN** an answer is printed at any stage after the sensor's own
- **THEN** serial shows volts, amperes and watts at the module's input beside it

#### Scenario: Sensor silent
- **WHEN** the sensor does not answer in its own stage
- **THEN** the stage says so, changes nothing, and no stage that raises a rate is offered

### Requirement: Power is known before any rate is raised
No stage SHALL raise a rate before the power of the present load was measured and recorded: idle, the CPU's answer, the GPU's answer, and a minute of steady launches. For rates up to the target, the measurement SHALL be the module's sensor on the bare board, beside the recorded reading under Linux at the target's rates. For rates above the target, it SHALL be a meter at the board's supply.

#### Scenario: No measurement recorded
- **WHEN** the repository holds no power figure for the stage before a stage that raises a rate
- **THEN** the image does not offer that stage

#### Scenario: Measured load above the plan
- **WHEN** the present load draws more than the plan's limit
- **THEN** no stage that raises a rate is run, and the record says so

#### Scenario: Above the target without a meter
- **WHEN** a stage would go above the target and only the module's sensor was read
- **THEN** the stage is not offered

### Requirement: One clock in a run, chosen by the person at the board
A stage SHALL change one of GPU clock, memory rate and CPU rate, except the stage that sets all three to rates that each passed alone. It SHALL run only when a file on the stick names it, with a person present who can cut the power, and only if the stage before it is recorded as passed. Without the file the kernel SHALL ask for no rate.

#### Scenario: File absent
- **WHEN** the stick has no line for a stage
- **THEN** the rates are those the board chose by itself, as before this change

#### Scenario: Two stages named
- **WHEN** the file names two stages that change a rate
- **THEN** neither is run, and serial says why

### Requirement: Only listed rates are asked for
The kernel SHALL send only rates from a list in the image, each with a recorded source: up to the target the plan's steps for the GPU's core clock, one rate for the memory and one setting for the CPU; above the target, and only with a meter's reading, the plan's two further rates. It SHALL never ask for 1173 MHz. A refusal by the power controller SHALL end the stage and SHALL NOT be asked again.

#### Scenario: The list
- **WHEN** the image is built
- **THEN** its list holds, up to the target, the steps from 306 to 612 MHz that the power controller offers, 2133 MHz for the memory and the one CPU setting that gives 1420.8 MHz; and above the target 3199 MHz for the memory and 918 MHz for the GPU's core clock

#### Scenario: Rate not on the list
- **WHEN** the file names a rate that is not on the list
- **THEN** nothing is sent

#### Scenario: Refused
- **WHEN** the power controller refuses a request
- **THEN** the stage ends with the answer's words on serial, and work goes on only at the rates before

#### Scenario: CPU setting outside the firmware's limits
- **WHEN** the setting computed for the CPU's target lies outside the lowest and highest that the power controller reports
- **THEN** nothing is written

### Requirement: A rate rises in steps, each looked at
A stage up to the target SHALL raise its rate in the steps the plan names. After each step it SHALL run a steady load of 10 seconds. While any rate is above the boot's, the kernel SHALL look at the module's input voltage and current and at the temperature at least four times a second, and SHALL print them once a second.

#### Scenario: Next step
- **WHEN** a step's 10 seconds of load end with every look within the limits
- **THEN** the next step is asked for, or at the last step the compared pass begins

### Requirement: A raised rate falls back by itself
The kernel SHALL ask for the rate before the stage, by itself, as soon as a look passes one of the plan's limits or cannot be made, the power controller reports another rate than it promised, or a result is wrong. The stage SHALL then end as not passed. The limits SHALL be recorded with the stage, and SHALL lie below the module's rating and below the firmware's own alarms.

#### Scenario: Current above the limit
- **WHEN** one look shows more current at the module's input than the plan's limit
- **THEN** the rate before is asked for, serial names the look and the limit, and the stage ends as not passed

#### Scenario: Other limits
- **WHEN** one look shows more power or a higher temperature than the plan's limit, a lower voltage than its limit, or a rise against the step before above its margin
- **THEN** the same happens as for the current

#### Scenario: Sensor lost during a stage
- **WHEN** two looks in a row fail while a rate is raised
- **THEN** the rate before is asked for, as for a limit

#### Scenario: Fall back not answered
- **WHEN** the request for the rate before gets no answer
- **THEN** no further launch starts, the fan is at full speed, and serial tells the person to cut the power

#### Scenario: Near the module's rating
- **WHEN** one look reaches the limit at which the plan stops instead of falling back
- **THEN** no further launch starts, the fan is at full speed, and serial tells the person to cut the power

### Requirement: A stage above the target begins with a short burst and has limits
A stage above the target SHALL begin with load of at most 10 seconds, after which it waits for the person at the board. The stage SHALL end itself when the chip reaches 85 °C. The limit at the supply SHALL be stated in the stage's record together with the reading of the burst.

#### Scenario: Burst above the limit
- **WHEN** the reading during the burst is above the plan's limit
- **THEN** the person cuts the power, and the stage is recorded as not run

#### Scenario: Hot chip
- **WHEN** the chip reaches 85 °C during any stage
- **THEN** launches stop, the fan is at full speed, and serial names the temperature and the rates

### Requirement: Above the target the limit protects the supply and the module
The limit of a stage above the target SHALL be no higher than the plan's limit for the supply, and SHALL keep the module's input within its rating. Until the share of the rest of the board was measured, the whole reading at the supply SHALL be counted as the module's. At its end a stage SHALL ask for the rate before.

#### Scenario: Share of the rest not measured
- **WHEN** no measurement says how much of the reading is the carrier's, the fan's and the stick's
- **THEN** the limit at the supply is the module's rating alone

#### Scenario: Reading near the plan's limit
- **WHEN** a stage's reading is above 32 W and at or below its limit
- **THEN** the stage may finish, and no further stage above the target is run

#### Scenario: Stage ends
- **WHEN** any stage that changed a rate ends, passed or failed, and the power controller still answers
- **THEN** the rate before is asked for, and serial shows the rates reported after it

### Requirement: The rate seen is the rate recorded
After each request and after each answer the kernel SHALL print the rates that the power controller reports, and for the CPU the rate measured from its counters. A speed SHALL be recorded for the rates seen, not for the rates asked for. A run SHALL be called "at the target" only if each rate seen lies within 5 % of the recorded rate under Linux.

#### Scenario: Request not held
- **WHEN** the memory rate seen after an answer is not the one asked for
- **THEN** the record holds the rate seen, and the stage is not called by the rate asked for

#### Scenario: Answer and reading rate disagree
- **WHEN** the power controller reports the rate asked for, and the kernels read no faster than at the rate before
- **THEN** the record says that the rate is not confirmed, and no speed is recorded for it

#### Scenario: One rate short of the target
- **WHEN** a stage ended at a step below the target
- **THEN** the record names the rate reached, and no table calls the run "at the target" or "at equal clocks"

### Requirement: Nothing outlasts a power cut
A stage SHALL write nothing that the board keeps without power: no fuse, no firmware, no stored setting, no register of the power sensor. The first cold start after a stage that changed a rate SHALL show the rates of a start before it.

#### Scenario: Cold start after a stage
- **WHEN** the board starts cold without a line for a stage
- **THEN** serial shows the GPU's core clock, the memory rate and the CPU's setting that a start before the stage showed

### Requirement: The answer is checked at every rate
At each stage that changed a rate the recorded question SHALL give the reference tokens, and every result of the GPU SHALL be compared in a second pass.

#### Scenario: Wrong result at a higher rate
- **WHEN** one result of the compared pass is wrong at a raised rate
- **THEN** the stage fails, the rate before is asked for, and the next run is at the rates before
