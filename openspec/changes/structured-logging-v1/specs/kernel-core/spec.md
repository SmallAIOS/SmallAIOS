# Spec Delta

## MODIFIED Requirements

### Requirement: Per-Operator Time Budgets
The scheduler SHALL track per-operator execution time and enforce configurable time budgets.

#### Scenario: Operator within budget
- WHEN an ONNX operator completes within its configured time budget
- THEN the scheduler MUST continue execution normally with no diagnostic action

#### Scenario: Operator exceeds soft budget
- WHEN an ONNX operator execution time exceeds its soft budget (1x configured budget)
- THEN the scheduler MUST emit a structured log record of severity `warning` with operator name, actual time, and budget
- AND inference MUST continue normally

#### Scenario: Operator exceeds hard limit
- WHEN an ONNX operator execution time exceeds its hard limit (10x budget or configurable)
- THEN the scheduler MUST abort the inference session with an OperatorTimeout error
- AND MUST emit a structured log record of severity `err` for the timeout event

#### Scenario: Whole-inference timeout
- WHEN the total wall-clock time for an onnx_run call exceeds the configured inference_timeout_ms
- THEN the scheduler MUST abort the inference at the next yield point with a TimedOut error
