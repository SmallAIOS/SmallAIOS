# Spec Delta

## ADDED Requirements

### Requirement: Per-read SHA-384 block verification
On every `read_block` from a squashfs mount, the FS layer SHALL compute the SHA-384 of the bytes read and SHALL compare against the manifest's recorded hash for that block. If the hashes do not match, the read SHALL return `Err(BlockError::BadCrc)` and SHALL NOT pass any byte of the corrupt block to the caller. The corruption event SHALL be appended to the audit log with the block number, expected hash, and observed hash.

#### Scenario: Correct block passes through
- **WHEN** a read returns bytes whose SHA-384 matches the manifest
- **THEN** the bytes SHALL be returned to the caller
- **AND** no audit record SHALL be appended

#### Scenario: Corrupted block fails closed
- **WHEN** a read returns bytes whose SHA-384 does NOT match the manifest entry
- **THEN** the call SHALL return `Err(BlockError::BadCrc)`
- **AND** zero bytes of the corrupt block SHALL be visible to the caller
- **AND** an audit record `block_hash_mismatch` SHALL be appended

#### Scenario: SHA-384 reused from existing security crate
- **WHEN** the integrity layer hashes a block
- **THEN** it SHALL call into the existing `security` crate's SHA-384 implementation
- **AND** SHALL NOT introduce a separate hash implementation

## MODIFIED Requirements

### Requirement: Mount-time manifest verification
At squashfs mount time, the kernel SHALL: (1) read the manifest footer (per `fs-squashfs-readonly`), (2) verify the signed envelope in the footer, which covers the manifest hash array, for the purpose `filesystem-image` against a key that the current key manifest trusts, (3) refuse the mount with `Err: squashfs signature invalid` if verification fails. No data block SHALL be served from the mount before the signature passes.

#### Scenario: Valid signature mounts
- **WHEN** the footer signature verifies against a key trusted for `filesystem-image`
- **THEN** mount SHALL succeed and reads SHALL be served

#### Scenario: Invalid signature rejected
- **WHEN** the footer signature fails verification
- **THEN** mount SHALL fail with `Err: squashfs signature invalid`
- **AND** an audit record `mount_signature_invalid` SHALL be appended

#### Scenario: Envelope for another purpose rejected
- **WHEN** the footer carries a valid envelope whose purpose is not `filesystem-image`, or that names another architecture or board
- **THEN** mount SHALL fail with `Err: squashfs signature invalid`

## REMOVED Requirements

### Requirement: Per-read SHA-3-256 block verification
**Reason**: CNSA 2.0 accepts SHA-384 and SHA-512 only, and no signed image is in use yet.

**Migration**: Replaced by "Per-read SHA-384 block verification" with the same behaviour. Images are built again; old images are refused.
