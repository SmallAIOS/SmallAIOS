# Spec Delta

## MODIFIED Requirements

### Requirement: Operator-Level Scheduler Integration
The runtime SHALL insert mandatory scheduler yield points between every operator in the execution graph and support per-operator time budgets.

#### Scenario: Yield between operators
- WHEN the runtime executes an inference graph
- THEN it MUST yield to the scheduler after each operator completes
- AND the yield MUST allow higher-priority tasks (SYSTEM, IPC) to execute before inference resumes

#### Scenario: Per-operator timing
- WHEN an operator executes during inference
- THEN the runtime MUST measure its wall-clock execution time
- AND MUST compare the measured time against the operator's configured budget

#### Scenario: Operator budget exceeded
- WHEN an operator's execution time exceeds its soft budget
- THEN the runtime MUST emit a structured log record of severity `warning` with operator name, actual time, and budget
- AND MUST continue inference normally

#### Scenario: Operator hard timeout
- WHEN an operator's execution time exceeds its hard limit (default: 10x budget)
- THEN the runtime MUST abort the inference and return OnnxError::OperatorTimeout
- AND MUST emit a structured log record of severity `err` with operator name, actual time, and limit

## ADDED Requirements

### Requirement: Operator budgets can be switched on for normal runs
A session SHALL accept operator budgets together with a clock. `Session::run` and the CPU decoder session SHALL then check every operator they dispatch, with a control-flow operator counted as one. An execution path that cannot measure its operators SHALL refuse budgets. Without budgets a session SHALL NOT read a clock for each operator. The container SHALL switch budgets on with `SMALLAIOS_OPERATOR_BUDGETS=on`; the default SHALL be off.

#### Scenario: Overrun in a normal run
- **WHEN** a session has budgets and `Session::run` executes an operator that takes longer than its budget and less than its hard limit
- **THEN** one `onnx.budget_exceeded` record SHALL give the node name, the operator type, the time and the budget
- **AND** the result SHALL be the same as without budgets

#### Scenario: Overrun in a chat answer
- **WHEN** the CPU decoder session has budgets and one of its operators exceeds the hard limit
- **THEN** the generation SHALL end with an error that names the operator and the time
- **AND** one `onnx.operator_timeout` record SHALL be written

#### Scenario: Path without measurement
- **WHEN** budgets are given to a session that runs on the hybrid CUDA path
- **THEN** creating the session SHALL fail and say that budgets are not checked there

#### Scenario: Default
- **WHEN** the container starts without the setting
- **THEN** no operator SHALL be measured, and no inference SHALL end because of a budget
