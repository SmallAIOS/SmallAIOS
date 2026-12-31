# Spec Delta

## Purpose

States how a change that makes a language model faster on a board is staged, measured and checked, so that every published speed belongs to an answer that was checked and to a named earlier measurement.

## ADDED Requirements

### Requirement: A stage names where it starts and what it expects
Before a speed stage runs on a board, the repository SHALL hold for it the logged value it starts from, with the run that logged it, and the expected value with its basis. A gain without a basis SHALL be written as unknown, with the measurement that will resolve it.

#### Scenario: Expected value without a basis
- **WHEN** a stage is planned and nothing measured supports a figure for its gain
- **THEN** its entry says "unknown, measure first" and names the measurement

#### Scenario: Result recorded
- **WHEN** a stage has run
- **THEN** the benchmark page shows the starting value, the expected value and the measured value side by side

### Requirement: Same question, same timers
A stage SHALL be measured with the recorded question, the same definitions of prompt rate and answer rate as the stage it is compared with, and greedy choice. Prompt rate SHALL be prompt tokens divided by the time until the first answer token is known. Answer rate SHALL be the answer tokens after the first, the end included, divided by the time between the first and the last.

#### Scenario: Figure from another question
- **WHEN** a speed was taken with another question or another way of counting
- **THEN** it is not set beside the stage's starting value

#### Scenario: Short answer
- **WHEN** a factor rests on the recorded question's 7 steps alone
- **THEN** the page calls it provisional

### Requirement: A speed counts only with a checked answer
A stage's speed SHALL be reported only if the answer's tokens equal the recorded reference in the timed run. Where a stage keeps the order of every sum, its results SHALL have the bits of the code before it. Where it does not, each result SHALL lie within a bound that was committed before the run, and the largest distance of the logits from the CPU's SHALL be printed.

#### Scenario: Wrong token
- **WHEN** one token of the timed answer differs from the reference
- **THEN** the run is recorded as failed and its speed is in no table

#### Scenario: Bits differ where the order was kept
- **WHEN** a stage that claims equal bits gives one result with other bits
- **THEN** the stage fails, and serial names the first such result

#### Scenario: Bound not committed
- **WHEN** a stage changes the order of a sum and no bound for it is in the repository
- **THEN** the image does not offer the stage

### Requirement: A timed run that nobody compares has the logits of a compared one
Where an accelerator's results in the timed run are not compared one by one, the logits of the timed run SHALL have the bits of those of a run of the same boot in which every result is compared. No stage SHALL drop this comparison.

#### Scenario: Logits differ between the two runs
- **WHEN** one logit of the timed run has other bits than in the compared run
- **THEN** the stage fails, its speed is in no table, and serial names the position

### Requirement: Repeats
A stage's figure on a bare board SHALL be the median of at least 3 boots, reported with the lowest and the highest value and the number of boots.

#### Scenario: One boot only
- **WHEN** a stage has run in one boot
- **THEN** its figure is marked as a single run

### Requirement: Rates, cores, heat and power belong to a figure
Each recorded speed SHALL carry the GPU, memory and CPU rates seen during the run, the number of CPU cores that worked, the highest chip temperature, and the power, named by where it was read: at the module's own sensor, at the supply, or both. A value that was not measured SHALL be written as not measured.

#### Scenario: Memory rate moved
- **WHEN** the memory rate was not the same at all looks of a run
- **THEN** the record holds each rate seen

#### Scenario: No meter
- **WHEN** a run was made with the module's sensor read and no meter at the supply
- **THEN** its record gives the sensor's reading as the module's input, and says "at the supply: not measured"

#### Scenario: Nothing read
- **WHEN** a run was made without any power measurement
- **THEN** its record says "power: not measured"

### Requirement: The parts of the time are measured, not guessed
An image built for measuring SHALL print, for the timed answer, the time spent in each part of a GPU launch, the time in each kind of CPU operator, and how many waits were not done at the first look. The parts of a launch SHALL add up to the reported time beside a launch within the margin that the stage states.

#### Scenario: Parts do not add up
- **WHEN** the printed parts differ from the whole by more than the stated margin
- **THEN** serial says so, and the split is not used to plan the next stage

### Requirement: An answer says where its work ran
Beside each answer the kernel SHALL print, for each kind of operator, whether the CPU or an accelerator did it and how often. If an accelerator fails in the middle of an answer, the answer SHALL end with the reason, and the CPU SHALL NOT complete it.

#### Scenario: Launch fails in the middle of a token
- **WHEN** an accelerator's result is late, missing or outside its bound
- **THEN** the answer ends, serial names the reason, and no token after it is printed as the accelerator's

#### Scenario: Stage without its accelerator part
- **WHEN** an image lacks the accelerator's part of a stage
- **THEN** the stage is not offered, and nothing runs on the CPU under the stage's name

### Requirement: More load on a board waits for a power measurement
A stage that puts more CPU cores to work, or that raises a clock or a memory rate, SHALL run on a board only after the power of the load before it was measured and recorded, and only with a stated limit and a stated way back. Up to the rates and the number of cores that were measured under Linux on the same board, the measurement MAY be the module's own sensor, read on the bare board. Above them it SHALL be a meter at the supply. A stage that does neither SHALL NOT wait for a measurement.

#### Scenario: More cores, nothing measured
- **WHEN** no power figure is recorded for the answer on one core
- **THEN** the answer on more cores is not run on the board

#### Scenario: More cores than Linux had
- **WHEN** the answer would use more cores than the recorded Linux run had online, and no meter's reading is recorded
- **THEN** it is not run on the board

#### Scenario: Stage at today's clocks on one core
- **WHEN** a stage changes neither cores nor rates
- **THEN** it runs without a power measurement, and its record says "power: not measured" if there was none

### Requirement: Shared-out CPU work keeps each row's order
When a matrix product is shared among CPU cores, each output SHALL be computed on one core in the order of the single-core code, and the result SHALL have its bits. Cores that only compute SHALL NOT allocate memory.

#### Scenario: Eight cores
- **WHEN** the recorded question is answered with 1, 2, 4 and 8 cores
- **THEN** all logits have the same bits in the four runs
