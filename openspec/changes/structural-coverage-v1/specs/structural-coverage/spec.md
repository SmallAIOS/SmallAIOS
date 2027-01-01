# Spec Delta

## Purpose

Defines how decision, condition and MC/DC coverage are measured for SmallAIOS, where the safety-critical scope is declared, and what evidence the scope gate accepts.

## ADDED Requirements

### Requirement: Decision and condition coverage measurement
The CI pipeline SHALL measure, for every crate in the host test matrix, whether each boolean condition was evaluated both true and false, and SHALL publish the result per crate on every pull request.

#### Scenario: Report produced on a pull request
- **WHEN** the coverage job runs on a pull request
- **THEN** a report MUST list, per crate, the number of conditions, the number observed both true and false, and the resulting percentage
- **AND** the report MUST be retained as a build artifact

#### Scenario: Measurement does not change the line-coverage gate
- **WHEN** condition measurement is enabled
- **THEN** the existing line-coverage threshold MUST be evaluated on the same test run
- **AND** its threshold value MUST be unchanged by this capability

#### Scenario: Compiler cannot produce the measurement
- **WHEN** the pinned toolchain rejects the condition instrumentation option
- **THEN** the job MUST fail with a message naming the toolchain and the option
- **AND** it MUST NOT fall back to reporting line coverage as condition coverage

### Requirement: Safety-critical scope manifest
The repository SHALL contain one manifest that lists every source file to which the 100% structural-coverage claim applies, each with the requirement identifier it traces to.

#### Scenario: Manifest entry is well formed
- **WHEN** the manifest is validated
- **THEN** every entry MUST name an existing source file and a requirement identifier
- **AND** validation MUST fail for an entry whose file does not exist

#### Scenario: Scope cannot shrink silently
- **WHEN** a pull request removes an entry from the manifest
- **THEN** validation MUST fail unless the removal carries a recorded reason in the manifest's removal log

### Requirement: Scope condition gate
For every file in the scope manifest, the gate SHALL require each condition outside test code to be observed both true and false, or to carry a recorded justification.

#### Scenario: Uncovered condition in scope
- **WHEN** a condition in a scoped file was observed with only one outcome and has no justification
- **THEN** the gate MUST report the file, line and missing outcome
- **AND** the gate result MUST be failure

#### Scenario: Justified condition
- **WHEN** a condition in a scoped file has a justification naming the condition and the reason it cannot take one outcome
- **THEN** the gate MUST accept it
- **AND** the report MUST list every justification in force

#### Scenario: Stale justification
- **WHEN** a justification refers to a condition that no longer exists or that is now covered both ways
- **THEN** the gate MUST fail and name the stale justification

#### Scenario: Test code is not counted
- **WHEN** a scoped file contains inline test modules
- **THEN** conditions inside those modules MUST NOT count toward or against the gate

### Requirement: MC/DC evidence for tree-shaped decisions
The gate SHALL accept condition coverage as MC/DC evidence only for a decision whose short-circuit evaluation graph is a tree, meaning no condition can be reached by more than one path.

#### Scenario: Pure conjunction
- **WHEN** a scoped decision is `a && b && c` and every condition was observed both true and false
- **THEN** the gate MUST record the decision as MC/DC covered

#### Scenario: Mixed operators that share a condition
- **WHEN** a scoped decision is `(a && b) || c`, in which `c` is reachable from both `a` false and `b` false
- **THEN** the gate MUST classify it as not tree-shaped
- **AND** it MUST NOT accept condition coverage alone as MC/DC evidence for it

### Requirement: MC/DC evidence for other decisions
A scoped decision that is not tree-shaped SHALL carry an independence-pair table, and the gate SHALL validate that the table shows each condition independently changing the outcome.

#### Scenario: Valid table
- **WHEN** a table lists, for each condition, two test vectors that differ only in that condition and produce different outcomes
- **THEN** the gate MUST accept the decision as MC/DC covered

#### Scenario: Table missing a condition
- **WHEN** a table has no independence pair for one condition of its decision
- **THEN** the gate MUST fail and name the decision and the condition

#### Scenario: Table does not match the code
- **WHEN** the decision's conditions change and the table is not updated
- **THEN** the gate MUST fail and report the mismatch

#### Scenario: No table
- **WHEN** a non-tree decision in scope has no table
- **THEN** the gate MUST fail and name the decision

### Requirement: Gate enforcement stages
The scope gate SHALL run on every pull request, reporting without failing the workflow until the scope first reaches full coverage, and failing the workflow from then on.

#### Scenario: Reporting stage
- **WHEN** the scope has not yet reached full coverage
- **THEN** the job MUST publish the gap list
- **AND** the job MUST be marked as reporting only in its name or summary

#### Scenario: Enforcing stage
- **WHEN** the scope has reached full coverage and enforcement is switched on
- **THEN** any uncovered, unjustified condition or unvalidated decision in scope MUST fail the job

### Requirement: Local reproduction
A developer SHALL be able to produce the same reports locally with one documented command per report.

#### Scenario: Local run matches CI
- **WHEN** a developer runs the documented scope-gate command on a commit
- **THEN** the gap list MUST match the one CI produces for that commit

### Requirement: Stated limits of the evidence
The project documentation SHALL state what the structural-coverage evidence does not establish.

#### Scenario: Limits are documented
- **WHEN** a reader opens the structural-coverage documentation
- **THEN** it MUST state that the tooling is not qualified under DO-330
- **AND** it MUST state that measurement is taken on host test builds at source level, not on target object code
