# Spec Delta

## Purpose

Defines the matrix product of 8-bit weights with 8-bit activations, so that processors and hardware without a floating-point vector unit can run a decoder and be tested exactly.

## ADDED Requirements

### Requirement: Integer form of the matrix product
The product SHALL quantize each row of activations to signed 8-bit numbers with one scale, multiply it with weights in the operator contract's 8-bit encoding into 32-bit sums, and scale each sum back to `f32`. The formula and rounding SHALL be documented with the contract.

#### Scenario: Hand-computed case
- **WHEN** a small product with known numbers is computed
- **THEN** scale, 8-bit activations, sums and results equal the written values

#### Scenario: Row of zeros
- **WHEN** all activations of a row are zero
- **THEN** its results are zero and nothing is divided by zero

#### Scenario: Not a number
- **WHEN** an activation is not finite
- **THEN** the product reports an error

### Requirement: Integer sums are exact
Every implementation SHALL give bit-identical 32-bit sums. Lengths for which a sum could overflow SHALL be refused.

#### Scenario: Plain against vector code
- **WHEN** random and extreme rows, all at plus or minus 127 included, are computed by both
- **THEN** every sum is equal, at every tested vector length

#### Scenario: Too long
- **WHEN** a row is longer than the documented limit
- **THEN** the product is refused before it starts

### Requirement: Only a written list of vector instructions
The vector form SHALL use only instructions from a written list that an integer-only vector unit with 32-bit elements offers.

#### Scenario: Instruction outside the list
- **WHEN** a floating-point, 64-bit element or unlisted vector instruction is in the kernel
- **THEN** the check of the disassembly fails and names it

#### Scenario: Instructions that ran
- **WHEN** a model answers in QEMU with only the small vector extension
- **THEN** every vector instruction that was executed is on the list

### Requirement: Use only where the answer stays right
A model SHALL be run in this form only if its recorded reference answer stays the same. How often the next token agrees over the test prompts SHALL be recorded.

#### Scenario: Granite 350M
- **WHEN** Granite 350M runs in this form on the recorded question
- **THEN** the answer tokens equal the reference, or the form is not used for it and the finding goes to the owner
