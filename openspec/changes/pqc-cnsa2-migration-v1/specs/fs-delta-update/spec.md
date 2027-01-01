# Spec Delta

## MODIFIED Requirements

### Requirement: Pre-apply integrity checks
Before any byte is written to the inactive partition, the delta-update flow SHALL verify:
1. The signed envelope of the delta payload is valid for the purpose `delta`, this board and a trusted key.
2. The reference-blob hash declared in the delta payload matches the SHA-384 of the active squashfs partition currently on disk.

If either check fails, no inactive-partition writes SHALL occur and the flow SHALL return `Err: delta verification failed` with details of which check failed.

#### Scenario: Forged delta rejected
- **WHEN** a delta payload arrives with an invalid signature
- **THEN** verification SHALL fail before any disk write
- **AND** SHALL append an audit record `delta_signature_invalid`

#### Scenario: Security version too low
- **WHEN** a validly signed delta has a security version below the stored minimum
- **THEN** verification SHALL fail before any disk write

#### Scenario: Wrong-version reference rejected
- **WHEN** a delta payload's `reference_hash` does not match the active squashfs's actual hash
- **THEN** verification SHALL fail with `Err: delta reference mismatch (expected <a>, found <b>)`
- **AND** SHALL append an audit record naming both hashes

### Requirement: Post-apply integrity checks
After the bsdiff applier finishes writing to the inactive partition, the flow SHALL:
1. Verify the SHA-384 manifest in the new partition's footer against every block in the partition.
2. Verify the signed envelope in the footer, which covers the manifest's hash array.

If either check fails, the inactive-slot record SHALL be marked `valid=0` and the flow SHALL return `Err: post-apply verification failed`. The active slot SHALL remain in service.

#### Scenario: Post-apply manifest mismatch fails closed
- **WHEN** the post-apply per-block verify finds a single mismatched block
- **THEN** the flow SHALL return `Err: manifest hash mismatch at block <n>`
- **AND** the inactive-slot boot config record SHALL remain `valid=0`
- **AND** the active slot SHALL continue serving inference normally

#### Scenario: Post-apply signature verify
- **WHEN** the manifest array hashes correctly but the signed envelope in the footer does not verify
- **THEN** the flow SHALL return `Err: footer signature invalid`
- **AND** the inactive-slot record SHALL remain `valid=0`
