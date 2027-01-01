# Spec Delta

## Purpose

States how SmallAIOS is compared with other LLM engines on the same hardware, so
that a published figure says which system is faster and not which one had higher
clocks, smaller weights or another way of counting.

## ADDED Requirements

### Requirement: Same board, weights, prompt and choice
All engines in one table SHALL run on the same board with the same model revision, the same weight data type, the same prompt token ids, the same answer length limit, greedy choice and one request at a time, without reuse of an earlier prompt. The checksum of each weight file SHALL be recorded.

#### Scenario: Prompt sent to a host
- **WHEN** a host gets a question
- **THEN** it gets the recorded token ids, and not text for its own chat template

#### Scenario: Quantized weights
- **WHEN** a host runs with weights of another data type than SmallAIOS
- **THEN** its result is in a table of its own that names the data type, and is not set against SmallAIOS's rate

#### Scenario: Weight file converted by somebody else
- **WHEN** a host needs the weights in another file format
- **THEN** the converted tensors are compared with the pinned revision before the results are published

### Requirement: Tokens decide whether a run counts
A speed SHALL be reported only for a setup whose answer to the recorded question equals the reference tokens, or differs from them by rounding as the scenario below defines it. The margin for that SHALL be committed before the first counted run. For the longer question the position of the first token that differs from the reference SHALL be reported beside the speed.

#### Scenario: Wrong answer to the recorded question
- **WHEN** a token of the answer differs from the reference, and not by rounding
- **THEN** the run is kept as failed, its speed is in no table, and the page names the setup and the first difference

#### Scenario: Close second choice
- **WHEN** the first token that differs is the reference's second choice at that step, and the logits of the two are closer than the committed margin
- **THEN** the speed is shown with the mark "differs by rounding" and the position, and the setup runs once more with a more exact data type in a table of its own, if the host has one

#### Scenario: Long answer goes another way
- **WHEN** a setup gave the recorded answer, and its longer answer differs from token 60 on
- **THEN** its speed is shown together with "same as the reference for 59 tokens"

### Requirement: One definition of speed
Prompt rate SHALL be prompt tokens divided by the time until the first answer token is known. Answer rate SHALL be the answer tokens after the first, the end token included, divided by the time between the first and the last. A rate printed by an engine that counts otherwise SHALL be calculated again from its counts and times.

#### Scenario: Engine counts the first token as well
- **WHEN** an engine divides 8 answer tokens by the time of 7 steps
- **THEN** the reported rate uses 7

#### Scenario: Empty first event
- **WHEN** a server sends an event without a token before it has worked on the prompt
- **THEN** the time to the first token ends at the first event that has a token

### Requirement: Engine times and client times stay apart
Times taken inside an engine and times taken by a client over HTTP SHALL be in separate columns with their names. Where one of the two does not exist for a system, the cell SHALL say so.

#### Scenario: Bare board without a network
- **WHEN** SmallAIOS on the bare board is in the table
- **THEN** it has engine times, and its client times read "none: no network driver"

#### Scenario: Host without usable engine times
- **WHEN** a host has only client times, and is set against SmallAIOS's engine times
- **THEN** the host's rate is called "at least", because it contains the host's server

### Requirement: Repeats and spread
Each setup under Linux SHALL run once without counting and then at least 5 times. A setup on the bare board SHALL run in at least 3 boots. Median, lowest and highest value SHALL be reported with the number of runs. A run SHALL NOT be left out without a stated reason.

#### Scenario: Fewer runs than required
- **WHEN** a setup has only one run
- **THEN** the page marks its figure as a single run

#### Scenario: Factor from a short answer
- **WHEN** a factor between two systems rests on the recorded question alone
- **THEN** the page calls it provisional and names the 7 steps

### Requirement: Clocks, power state and heat belong to a result
Each result SHALL hold the rates of GPU, memory and CPU during the run, the number of CPU cores and GPU units in use, the power mode, the highest chip temperature and signs of throttling. A value that was not measured SHALL be marked as not measured. For SmallAIOS the rates of memory and CPU SHALL be reported with each answer, on the CPU path as well.

#### Scenario: Memory rate changes during a run
- **WHEN** the memory rate is not the same at all looks
- **THEN** the result holds each rate seen, and the page does not give the run one rate

#### Scenario: Throttled run
- **WHEN** a throttle counter rises during a run
- **THEN** the run does not count, and the result file says why

### Requirement: Two questions, two tables
Results with Linux in its 25 W mode SHALL be kept apart from results with Linux held near the rates that SmallAIOS had. Beside each factor from the 25 W mode the page SHALL say that this mode limits the GPU to 408 MHz of 918 MHz, and that a host would probably be faster in the standard MAXN mode, which was not run. A result SHALL be called "at equal clocks" only if the recorded GPU, memory and CPU rates of both sides lie within 5 % of each other.

#### Scenario: Memory rate cannot be held
- **WHEN** Linux does not hold the memory at SmallAIOS's rate
- **THEN** the table is called "near SmallAIOS's clocks", names the difference, and draws no conclusion about the software alone

#### Scenario: SmallAIOS's cores run faster than the mode allows
- **WHEN** SmallAIOS's core rate is above the 1497.6 MHz of the 25 W mode
- **THEN** the CPU table is called "near", has both rates in its heading, and says which side the difference favours

#### Scenario: Memory rate cannot be read
- **WHEN** the memory rate under Linux is not measured
- **THEN** the runs near SmallAIOS's clocks are not made, and no table is called "at equal clocks"

### Requirement: Load stays within the board's supply and cooling
Runs SHALL be attended. A host SHALL NOT start in a power mode above 25 W. It SHALL be stopped when the chip reaches 85 °C, when the module draws more than 25 W for 5 seconds, or when its input current passes 4.8 A. The check before a run SHALL record the input voltage and current of the module. These limits SHALL be raised only by a later change, with measured power of the same load and the owner's decision.

#### Scenario: Board is in a mode that its cooling does not carry
- **WHEN** the board is in the 40 W, MAXN or MAXN_SUPER mode, or the mode is unknown
- **THEN** the script starts no host and names the mode

#### Scenario: Current cannot be read
- **WHEN** the module's input current cannot be read
- **THEN** the script starts no host

#### Scenario: Limit reached
- **WHEN** a limit is passed during a run
- **THEN** the host is stopped, and the run is recorded as stopped with the value

### Requirement: The board's Linux changes only by its owner
The script SHALL change no clock, power mode, package or system file and SHALL ask for no password. Every change that a run needs SHALL be on a list with its purpose, the command that makes it and the command that takes it back. Packages of the board's Linux and firmware SHALL NOT be upgraded for a comparison.

#### Scenario: Missing requirement
- **WHEN** disk space, a container runtime or a file is missing
- **THEN** the script starts nothing and says what is missing

#### Scenario: Board given back
- **WHEN** the last run is over and the commands of the list were carried out
- **THEN** power mode, clock limits and containers are as recorded before the first run

### Requirement: Hosts are pinned
Each host SHALL be started from an image or build named by its full checksum, with recorded options. Its version, image size and model checksum SHALL be in each result.

#### Scenario: Another image under the same name
- **WHEN** the image on the board has another checksum than the pinned one
- **THEN** the script does not start it

### Requirement: Footprint is measured beside speed
For each system the page SHALL give the time from process start to the first token, an estimate of the time from power-on to the first token, the most memory in use, and the size of the software without the model, each with the way it was measured.

#### Scenario: Different ways to measure memory
- **WHEN** two systems give their memory use by different means
- **THEN** the page names both and does not call the difference exact

#### Scenario: Host that reserves memory in advance
- **WHEN** a host reserves a share of memory that was set in its options
- **THEN** the page gives what the model needs, and the reserve apart, marked as our setting

### Requirement: Results can be traced and repeated
Each run SHALL leave one result file in a documented format, and every figure on the page SHALL come from such files. Result files SHALL hold no host name, user name, address, serial number or private path.

#### Scenario: Table made again
- **WHEN** the tables are made again from the committed files
- **THEN** they equal those on the page

### Requirement: The page says what the comparison does not show
Expectations SHALL be committed before the first counted run and SHALL NOT be changed afterwards. The page SHALL name the parts of SmallAIOS that ran on one CPU core, the strengths of a host that the setup does not use, and the limits of a 350M model as a test.

#### Scenario: SmallAIOS is slower
- **WHEN** a host is faster than SmallAIOS
- **THEN** the page gives the factor in its summary, before any figure where SmallAIOS is ahead

#### Scenario: Many requests at once
- **WHEN** a host was measured with several requests at once
- **THEN** the figures are in a table of their own that says SmallAIOS has no counterpart
