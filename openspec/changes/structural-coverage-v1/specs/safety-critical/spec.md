# Spec Delta

## MODIFIED Requirements

### Requirement: MC/DC 100% Structural Code Coverage
All safety-critical code paths SHALL achieve 100% Modified Condition/Decision Coverage as required by DO-178C DAL A. The safety-critical code paths are the files listed in the safety-critical scope manifest, and coverage is shown by the evidence methods the `structural-coverage` capability accepts.

#### Scenario: Achieve MC/DC for conditional logic
- WHEN a safety-critical function contains a boolean decision with multiple conditions
- THEN test cases MUST demonstrate that each condition independently affects the decision outcome
- AND coverage results MUST be recorded and traceable to the function under test

#### Scenario: Coverage gap remediation
- WHEN MC/DC analysis reveals uncovered conditions in safety-critical code
- THEN the project MUST either add test cases to cover the gap or provide a justified deactivated-code rationale
- AND the rationale MUST be approved and documented

#### Scenario: Coverage tool qualification
- WHEN MC/DC coverage is measured
- THEN the coverage tool MUST be qualified per DO-330 TQL-5 for verification tools
- AND tool qualification records MUST be maintained

#### Scenario: Claim is bounded by the scope manifest
- WHEN the project states that safety-critical code has 100% MC/DC
- THEN the statement MUST refer to the files in the safety-critical scope manifest
- AND the scope gate MUST pass for those files on the commit the statement is made about

#### Scenario: Claim while the gate is not yet passing
- WHEN the scope gate reports gaps
- THEN project documentation MUST describe 100% MC/DC as a target and MUST report the measured figure
