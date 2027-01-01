# Spec Delta

## MODIFIED Requirements

### Requirement: Container Boot Sequence Tests
Integration tests SHALL validate the full container startup lifecycle. They SHALL start the real container binary, and they SHALL test `--health-check` as a question to a running server: it passes only for a good answer from `/healthz`.

#### Scenario: Container startup and health check
- **GIVEN** a container binary built for the host target and started as a server
- **WHEN** the same binary runs with the `--health-check` flag and the server's port
- **THEN** it MUST print "ok" and end with exit code 0
- **AND** the server MUST have accepted connections within the configured timeout

#### Scenario: Health check without a server
- **GIVEN** no server on the port
- **WHEN** the binary runs with the `--health-check` flag
- **THEN** it MUST end with exit code 1 and print nothing that looks like success

#### Scenario: Health check against a wrong or silent answer
- **GIVEN** a service on the port that answers something other than a healthy `/healthz`, or does not answer
- **WHEN** the binary runs with the `--health-check` flag
- **THEN** it MUST end with exit code 1 within the time that the compose file allows the check

#### Scenario: Health check while the server is busy
- **GIVEN** a running server that is held by another client's unfinished request
- **WHEN** the binary runs with the `--health-check` flag
- **THEN** it MUST end with exit code 1, because the server answers one request at a time
- **AND** the documentation MUST say that a failed check can mean a busy server

#### Scenario: Container metrics export
- **GIVEN** a running container instance with one loaded model
- **WHEN** two inference requests were sent and the metrics endpoint is queried
- **THEN** the response MUST report 1 loaded model and 2 inference requests
- **AND** the response MUST contain no value that the server does not count; memory usage and uptime are not reported
- **AND** the response MUST be in a parseable format (Prometheus/OpenMetrics)

#### Scenario: Model file that cannot answer
- **GIVEN** a model directory with a file that cannot be loaded
- **WHEN** the metrics endpoint is queried
- **THEN** that file MUST NOT be counted as a loaded model
