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
