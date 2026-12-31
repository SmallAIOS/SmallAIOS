# Spec Delta

## MODIFIED Requirements

### Requirement: Manifest footer with signed envelope
A SmallAIOS-produced squashfs image SHALL have a sealed manifest footer appended after the squashfs's natural EOF. The footer SHALL contain: a magic number (`SmAIOSFS\0`), a version byte, a SHA-384 hash for every block in the image, a signed artifact envelope over the hash array, and the footer length. The footer SHALL be 4-byte aligned to satisfy squashfs's trailing-padding tolerance so external `mount -t squashfs -o loop` continues to work.

#### Scenario: External mount works
- **WHEN** a SmallAIOS squashfs image (with footer) is mounted on stock Ubuntu via `mount -t squashfs -o loop`
- **THEN** the mount SHALL succeed and contents SHALL be readable

#### Scenario: SmallAIOS reads footer first
- **WHEN** SmallAIOS opens a squashfs blob
- **THEN** the implementation SHALL read the last `footer_length` bytes first to locate and validate the manifest before any block read is honored

#### Scenario: Missing footer rejected by SmallAIOS
- **WHEN** a squashfs image without the SmallAIOS footer is presented
- **THEN** SmallAIOS SHALL refuse to mount it on `/models/` and SHALL log `Err: squashfs missing SmallAIOS manifest footer`
- **AND** the same image SHALL still mount on stock Linux (manifest is SmallAIOS-only, not part of squashfs)

## RENAMED Requirements

- FROM: `### Requirement: Manifest footer with ML-DSA-65 signature`
- TO: `### Requirement: Manifest footer with signed envelope`
