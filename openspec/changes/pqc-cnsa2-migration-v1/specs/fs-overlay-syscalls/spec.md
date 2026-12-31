# Spec Delta

## MODIFIED Requirements

### Requirement: Boot-time conflict detection
On every boot after a successful A/B swap into a new lower squashfs, the kernel SHALL scan the upper layer and SHALL append one audit record `overlay_conflict` for each upper entry that shadows a name now present in the new lower. The audit record SHALL include the name, the lower's SHA-384 (from the squashfs manifest), and the upper's SHA-3-256 (from the sidecar). No automatic resolution SHALL be attempted — the operator's upper continues to win.

#### Scenario: Newly-shadowing entry audited at boot
- **WHEN** before A/B swap the upper has `custom.onnx` and the lower has no `custom.onnx`
- **AND** an A/B swap brings in a new lower that has `custom.onnx`
- **THEN** on first boot of the new image an audit record `overlay_conflict{ name=custom.onnx, lower_sha384, upper_sha3 }` SHALL be appended

#### Scenario: Pre-existing conflict not re-audited
- **WHEN** an upper-shadow conflict was audited on a prior boot and neither upper nor lower has changed
- **THEN** the conflict SHALL NOT be re-appended on subsequent boots
