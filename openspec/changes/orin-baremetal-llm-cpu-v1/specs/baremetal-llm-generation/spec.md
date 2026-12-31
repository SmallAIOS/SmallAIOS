## Purpose

Defines how the kernel answers a prompt with a language model on a machine without an operating system, and how that stays within the rules that keep the board cool.

## ADDED Requirements

### Requirement: Answer a prompt with no operating system
With a checked model in memory, the kernel SHALL encode a prompt with the model's own tokenizer and chat format, generate an answer on the CPU and write it to serial as it is produced. No Linux, container or vendor runtime SHALL be involved.

#### Scenario: Same answer as the reference
- **WHEN** Granite 4.0 350M gets the reference prompt with greedy sampling
- **THEN** the token ids equal the recorded reference

#### Scenario: Own prompt
- **WHEN** the model directory holds a prompt file
- **THEN** that prompt is used, cut to a stated limit

#### Scenario: Something fails
- **WHEN** the model cannot be loaded or generation fails
- **THEN** the reason is on serial and the kernel goes on to its idle loop with the fan running

### Requirement: Inference obeys the temperature rules
Generation SHALL start only when the work gate accepts work, and SHALL end at the next operator when it is told to stop. The heartbeat, the temperature check and the live panel SHALL go on while the model is loaded and during generation. No single operator, and no part of loading between two checks, SHALL take longer than 2 seconds on the board.

#### Scenario: Chip gets too hot
- **WHEN** the monitor orders work to stop during generation
- **THEN** the answer ends with the reason on serial, and nothing restarts it by itself

#### Scenario: Chip gets too hot while loading
- **WHEN** the monitor orders work to stop while tokenizer or model are loaded
- **THEN** loading ends within 2 seconds, with the reason on serial

#### Scenario: Heartbeat during generation
- **WHEN** generation takes longer than a second
- **THEN** heartbeats and the uptime on the screen go on, at most one operator late

### Requirement: Answer shown on the screen
When the live panel runs, the prompt and the answer SHALL appear on the screen as they are produced, under the same rules for display memory as the panel. Text that does not fit SHALL scroll or be cut, and never leave its area. Characters the font lacks SHALL show as "?".

#### Scenario: No screen
- **WHEN** there is no live panel
- **THEN** generation works the same, with the answer on serial only

### Requirement: Speed reported from measurement
After an answer the kernel SHALL print the number of prompt and generated tokens, the time for each part, tokens per second, the cores used and the highest temperature, all measured in that run.

#### Scenario: Report
- **WHEN** an answer is complete
- **THEN** these values are on serial and the speed is on the screen

### Requirement: Fast kernels give the same answers
A faster kernel for a matrix product, with NEON or on several cores, SHALL be tested against the plain one within a stated tolerance and SHALL give the reference answer. If a core does not start, the kernel SHALL go on with those that did.

#### Scenario: Core missing
- **WHEN** starting one of the other cores fails or takes longer than its limit
- **THEN** serial names it and generation uses the remaining ones

#### Scenario: Fatal error with several cores
- **WHEN** any core has a fatal error
- **THEN** the other cores stop working, and the fan is at full speed as with one core
