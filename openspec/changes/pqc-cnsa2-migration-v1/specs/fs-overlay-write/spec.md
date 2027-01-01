# Spec Delta

## MODIFIED Requirements

### Requirement: Atomic write via stage-and-rename
Each `model_add` SHALL stage to `<name>.tmp` in the upper layer, write the SHA-3-256 fingerprint sidecar (`<name>.sha3`) and optional signed-envelope sidecar (`<name>.sig`), `fsync` the model file, then atomically `rename` over the final name. A crash before the rename SHALL leave no partially-visible model under `/models/`.

#### Scenario: Crash before rename leaves no visible file
- **WHEN** `model_add` writes bytes to `<name>.tmp` and the system crashes
- **THEN** on next boot `/models/<name>` SHALL not be visible (only the lower entry, if any)
- **AND** the orphan `<name>.tmp` SHALL be removed during boot cleanup

#### Scenario: Successful add visible after rename
- **WHEN** `model_add` completes the rename
- **THEN** `/models/<name>` SHALL serve the new bytes immediately
- **AND** `fsync(fd)` on the rename SHALL have made the change durable
