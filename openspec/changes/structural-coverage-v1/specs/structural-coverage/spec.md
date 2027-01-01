# Spec Delta

## Purpose

Defines how decision, condition and MC/DC coverage are measured for SmallAIOS, where the safety-critical scope is declared, what evidence the scope gate accepts, and how data and control couplings between components are listed and shown to be exercised.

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
- **AND** it MUST state that the coupling list and its evidence depend on a person's review, and which couplings exist only on the target
- **AND** it MUST state that the evidence is not a certification claim

### Requirement: Coupling list
The repository SHALL contain one checked-in list of the data and control couplings between components in which at least one side is in the scope manifest. It SHALL cover the areas it names as under analysis, starting with capability checks, syscall dispatch and boot integrity.

#### Scenario: Entry is well formed
- **WHEN** the list is validated
- **THEN** every entry MUST have a unique identifier, its kind (data or control), both sides, what crosses the boundary, the cases to be tested, a requirement identifier that exists, and the reviewer with a date
- **AND** an entry for data MUST state its meaning, unit, valid range and who writes it

#### Scenario: Kinds of coupling covered
- **WHEN** an area is under analysis
- **THEN** its entries MUST cover calls between components, parameters and return values, shared statics, and memory shared with hardware or firmware

#### Scenario: Area not analysed
- **WHEN** an area of the scope manifest is not yet under analysis
- **THEN** the report MUST name it as not analysed
- **AND** it MUST NOT appear as covered

### Requirement: Coupling list matches the code
The coupling gate SHALL derive coupling candidates from the source code of the areas under analysis and SHALL compare them with the list.

#### Scenario: Unlisted coupling
- **WHEN** the code contains a cross-component call or use of a shared static that the list lacks
- **THEN** the gate result MUST be failure and MUST name the file, line and both sides

#### Scenario: Unresolved place
- **WHEN** the tool cannot tell where a call leads, or what shares a piece of raw memory
- **THEN** it MUST report the place as unresolved
- **AND** the gate result MUST be failure until a person has matched it to an entry or recorded why it is no coupling

#### Scenario: Entry no longer matches
- **WHEN** a listed side no longer exists, or its signature or type changed after the recorded review
- **THEN** the gate result MUST be failure and MUST name the entry

### Requirement: Evidence that a coupling is exercised
The coupling gate SHALL count a case of a coupling as exercised only when a requirements-based test names it, both real components ran together in that test, and a person has confirmed that the test produces the case and checks the outcome.

#### Scenario: Both real components ran
- **WHEN** a passing test names a coupling case and a matching requirement
- **AND** the coverage data of that test run alone shows that both sides ran in production code
- **AND** the case has been confirmed in review
- **THEN** the gate MUST record the case as exercised

#### Scenario: One side is a stand-in
- **WHEN** a test replaces one side of the coupling with a mock, a model or test code
- **THEN** the gate MUST NOT record the coupling as exercised by that test

#### Scenario: Claimed but not reached
- **WHEN** a test names a coupling and its coverage data shows that one side did not run
- **THEN** the gate result MUST be failure and MUST name the test, the coupling and the side

#### Scenario: Test changed after confirmation
- **WHEN** the source of a confirmed test changes
- **THEN** the gate MUST NOT count its cases as exercised until they are confirmed again

#### Scenario: Unknown name
- **WHEN** a test names a coupling, case or requirement that does not exist
- **THEN** the gate result MUST be failure and MUST name the test

#### Scenario: Case not exercised
- **WHEN** a case has no such test, no justification, and no recorded state that says host tests cannot reach it
- **THEN** the gate result MUST be failure and MUST name the coupling and the case

### Requirement: Couplings outside the reach of host tests
A coupling that exists only on the target, or that no production code uses yet, SHALL stay in the list with that state and a reason, and SHALL NOT be counted as exercised.

#### Scenario: Published figure
- **WHEN** the coupling report is published
- **THEN** it MUST show the number of exercised cases out of all cases that are not justified
- **AND** it MUST show the cases that exist only on the target and those without a production caller separately

### Requirement: Coupling gate enforcement stages
The coupling gate SHALL run on every pull request in a job separate from the scope condition gate. It SHALL report without failing the workflow until enforcement is switched on, and SHALL fail the workflow from then on.

#### Scenario: Reporting stage
- **WHEN** enforcement is not switched on
- **THEN** the job MUST publish the gaps without failing the workflow
- **AND** its name or summary MUST say that it only reports

#### Scenario: Condition gate does not wait
- **WHEN** the scope condition gate is ready for enforcement and the coupling gate is not
- **THEN** it MUST be possible to enforce the condition gate alone

#### Scenario: Enforcing stage
- **WHEN** enforcement is switched on
- **THEN** any gate result of failure for an area under analysis MUST fail the job
