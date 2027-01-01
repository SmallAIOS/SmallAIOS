# Spec Delta

## MODIFIED Requirements

### Requirement: Model Checking CI Integration
All formal verification models SHALL be executed as part of the continuous integration pipeline. A model that did not finish SHALL count as not verified. A model with a known fault MAY stay in the pipeline only if a list in the repository names it with the reason and the change that will repair it.

#### Scenario: TLA+ models run in CI
- **WHEN** a pull request modifies scheduler or memory allocator code
- **THEN** the CI pipeline MUST execute the corresponding TLA+ model checker
- **AND** the build MUST fail if any safety property violation is found

#### Scenario: SPIN models run in CI
- **WHEN** a pull request modifies IPC or TCP code
- **THEN** the CI pipeline MUST execute the corresponding SPIN model checker
- **AND** the build MUST fail if any assertion violation or invalid end state is found in a model that is not on the list of known faults

#### Scenario: Lean 4 proofs checked in CI
- **WHEN** a pull request modifies tensor type definitions or capability system code
- **THEN** the CI pipeline MUST verify all Lean 4 proofs compile and check successfully
- **AND** the build MUST fail if any proof obligation remains unresolved

#### Scenario: Search ends too early
- **WHEN** a model checker reaches its time or memory limit
- **THEN** the model is reported as "not verified" and never as verified

#### Scenario: Listed model passes again
- **WHEN** a model on the list of known faults passes
- **THEN** the job fails until the model is taken off the list
