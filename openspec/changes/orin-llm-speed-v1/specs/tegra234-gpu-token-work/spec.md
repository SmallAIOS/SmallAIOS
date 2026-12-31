# Spec Delta

## Purpose

States how the work of one token reaches the Orin's GPU in fewer and larger pieces than one launch for each matrix product, and how each such piece is checked against the CPU.

## ADDED Requirements

### Requirement: Launches in one submit have independent inputs
Several launches SHALL be given to the GPU in one submit only if no launch of the group reads what another of the group writes. A group SHALL be one that the plan names; any other list of commands SHALL be refused before the doorbell.

#### Scenario: Three products of one vector
- **WHEN** the queries, keys and values of a layer are computed from the same vector
- **THEN** they are one submit with one wait at its end, and each result is as with three submits

#### Scenario: Dependent products
- **WHEN** a product's input is the result of another product
- **THEN** the two are not in one group unless a requirement for results that stay on the GPU covers them

#### Scenario: Unknown list
- **WHEN** a list of commands has a form that the plan does not name
- **THEN** the doorbell is not rung, and serial says which form it was

### Requirement: Every result row of a group has its sign before the submit
Before a submit, each row that any launch of the group will write SHALL hold a value that no computation can give. After the wait, a row that still holds it SHALL fail the answer.

#### Scenario: One launch of a group did not run
- **WHEN** two of three launches wrote their rows and one did not
- **THEN** the answer ends, and serial names the launch whose rows were not written

### Requirement: Several vectors in one pass keep each vector's sums
A kernel that multiplies several vectors by a matrix in one pass over the weights SHALL give, for each vector, the bits of the single-vector kernel. A prompt SHALL then read the weights once for each piece of vectors and not once for each token.

#### Scenario: Piece of eight
- **WHEN** eight prompt vectors go through a matrix in one launch
- **THEN** each of the eight results has the bits that the single-vector kernel gives for that vector

#### Scenario: Last piece is shorter
- **WHEN** a prompt of 37 tokens is taken in pieces of 8
- **THEN** the last piece has 5 vectors, and no result is computed or read for the 3 that are missing

### Requirement: Results that stay on the GPU are read back when they are compared
A result that the next kernel reads on the GPU SHALL NOT need to pass through the CPU in the timed answer. In the compared pass every such result SHALL be read back and judged: by equal bits where the kernel keeps the CPU's order, otherwise by the bound committed for that kernel.

#### Scenario: Norm on the GPU
- **WHEN** a norm's result feeds a product on the GPU
- **THEN** the timed answer does not read it, and the compared pass reads it and sets it against the CPU's within the norm's bound

#### Scenario: Result outside its bound
- **WHEN** a result read back in the compared pass is outside its bound
- **THEN** the step fails, and serial names the kernel, the layer and the first place

### Requirement: The compared pass judges each kernel alone
In the compared pass the CPU SHALL compute its own result for a kernel from the inputs that the GPU's kernel had, read back, and SHALL NOT pass its results on. A committed bound SHALL NOT be wider than the tolerance that the operator contract sets for that kind of kernel.

#### Scenario: Error from an earlier kernel
- **WHEN** a norm's result is within its bound and the product after it reads that result on the GPU
- **THEN** the CPU works out that product from the GPU's norm, and the product is judged by its own rule alone

#### Scenario: Bound wider than the contract's
- **WHEN** a kernel's committed bound is wider than the operator contract's tolerance for its kind
- **THEN** the image does not offer the stage

### Requirement: A reduction on the GPU reaches no more memory than a product does
A kernel that adds over a row SHALL be launched only in a form whose every descriptor field has a recorded source. It SHALL have its own stand-in on the CPU that adds in the kernel's order.

#### Scenario: Kernel with shared memory
- **WHEN** an image holds a kernel that needs shared memory and the fields for it have no recorded source
- **THEN** the launch is refused, as today

### Requirement: The token chosen on the GPU is the CPU's choice
When the GPU chooses the token, the compared pass SHALL read the logits back, and the CPU's choice from those logits SHALL equal the GPU's.

#### Scenario: Two equal logits
- **WHEN** the two largest logits are equal
- **THEN** the GPU chooses the one that the CPU's rule chooses

### Requirement: Guards run at least once for each token
In the timed answer the memory beside results and the ring's entries SHALL be compared at least once for each token. In the compared pass they SHALL be compared for each submit. In both, a second reader SHALL compare everything that is new for a submit before its doorbell. The PMU SHALL be looked after within its limit in both.

#### Scenario: Wrong new entry in the timed answer
- **WHEN** a command or descriptor that was written for a submit of the timed answer is not what the second reader works out
- **THEN** the doorbell is not rung

#### Scenario: Stray write in the timed answer
- **WHEN** a band beside a result changes during a token
- **THEN** the answer ends no later than at that token's end, serial shows where, and the board switches off

### Requirement: The first board run of a new form is a compared pass
A new form of submit or a new kernel SHALL run on the board first in a pass in which the CPU compares every result, and in the timed answer only after that pass was complete in the same boot.

#### Scenario: Compared pass fails
- **WHEN** the compared pass of a new form ends with a failure
- **THEN** no timed answer with that form runs in this boot
