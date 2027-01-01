# Spec Delta

## Purpose

Defines who may sign what, where signing keys live, and how keys are replaced or withdrawn during a service life of many years.

## ADDED Requirements

### Requirement: Root keys and role keys
The system SHALL embed three independent ML-DSA-87 root public keys. Root keys SHALL sign only key manifests, and every key manifest SHALL carry valid signatures of two different root keys that are not withdrawn. The key manifest SHALL list the role keys with their algorithm and allowed purposes.

#### Scenario: Role key used outside its purpose
- **WHEN** a model key signs a kernel image
- **THEN** verification SHALL fail

#### Scenario: Root key signs an artifact directly
- **WHEN** an artifact other than a key manifest is signed with a root key
- **THEN** verification SHALL fail

#### Scenario: One root key lost
- **WHEN** one root key is no longer available
- **THEN** a key manifest signed by the other two SHALL be accepted

#### Scenario: One stolen root key
- **WHEN** a key manifest is signed by only one root key, or twice by the same one
- **THEN** it SHALL be refused, whether it changes root keys, role keys or only the version

### Requirement: Rotation and revocation
A new key manifest SHALL be able to add, replace and revoke role keys, to replace a root key, and to withdraw one as long as two remain. The system SHALL refuse a key manifest whose version is lower than the stored one.

#### Scenario: Revoked key
- **WHEN** an artifact is signed with a key that the current key manifest lists as revoked
- **THEN** verification SHALL fail, whatever date the signature claims

#### Scenario: Old key manifest replayed
- **WHEN** a validly signed but older key manifest is presented
- **THEN** it SHALL be refused and an audit record SHALL be appended

### Requirement: Revocations reach the device
Each update SHALL carry the newest key manifest. The system SHALL check and store that manifest before it verifies the rest of the update. The system status SHALL show the version of the stored key manifest and when it was received, or that no trusted time was available.

#### Scenario: Update signed with a key revoked by its own manifest
- **WHEN** an update carries a newer key manifest that revokes the key with which the update is signed
- **THEN** the manifest SHALL be stored
- **AND** the update SHALL be refused

#### Scenario: Update without a key manifest
- **WHEN** an update carries no key manifest, or one older than the stored one
- **THEN** the update SHALL be refused and an audit record SHALL be appended

### Requirement: Emergency change of signature algorithm
The system SHALL embed two LMS public keys and an LMS verifier per SP 800-208. LMS SHALL be accepted only for an emergency key manifest and for artifacts whose role key that manifest lists. An emergency key manifest SHALL carry one valid LMS signature in addition to the two root signatures, and SHALL have the signed artifact name `emergency` and its own version counter.

#### Scenario: ML-DSA is broken
- **WHEN** a valid emergency key manifest withdraws all ML-DSA role keys and lists an LMS role key for `kernel-image`
- **THEN** a kernel image signed with that LMS key SHALL be accepted
- **AND** artifacts signed only with ML-DSA SHALL be refused from then on
- **AND** later key manifests without an LMS signature SHALL be refused

#### Scenario: Ordinary manifest version exhausted by an attacker
- **WHEN** the stored version of the ordinary key manifest has reached its highest possible value
- **THEN** a valid emergency key manifest SHALL still be accepted

#### Scenario: One stolen LMS key
- **WHEN** an emergency key manifest carries a valid LMS signature but fewer than two valid root signatures
- **THEN** it SHALL be refused

#### Scenario: LMS outside an emergency
- **WHEN** an artifact carries an LMS signature and no emergency key manifest has been accepted
- **THEN** verification SHALL fail

### Requirement: LMS private keys never leave their module
Production LMS private keys SHALL be created and used only in a hardware module that tracks their state. They SHALL NOT be exported, copied or restored from a backup. Loss of one SHALL be covered by the second LMS key in another module.

#### Scenario: Ceremony with LMS keys
- **WHEN** a production LMS key is created
- **THEN** the ceremony record SHALL show that export and backup are disabled and that the second key is in a different module

### Requirement: Rollback protection
Each signed image, delta, model and policy SHALL carry a security version. The system SHALL keep one minimum per purpose and artifact name, SHALL refuse versions below it, and SHALL state in its status whether that minimum is kept in protected storage.

#### Scenario: Older signed image
- **WHEN** a validly signed image with a security version below the minimum is presented
- **THEN** it SHALL be refused

#### Scenario: Faulty older model
- **WHEN** an authorised operator or a signed policy has raised the minimum for the model "A" and an older signed version of "A" is presented
- **THEN** it SHALL be refused
- **AND** the minimum of other models SHALL NOT change

#### Scenario: New model on trial
- **WHEN** a newer version of a model has been loaded but its minimum has not been raised
- **THEN** the previous version SHALL still load

#### Scenario: Unprotected counter
- **WHEN** the platform has no protected storage for the minimum version
- **THEN** the system status SHALL say that rollback protection does not stop an attacker with write access to storage

#### Scenario: Fallback to the previous slot
- **WHEN** a new image fails its start-up check and has not raised the minimum version
- **THEN** the previous image SHALL still be accepted

### Requirement: Signing outside the device
Production root keys and role keys SHALL be created and used outside SmallAIOS devices and outside CI runners. The signing tool SHALL export the exact bytes to be signed and accept a signature made by another device or program.

A device key SHALL sign only audit checkpoints and SHALL never be accepted for an artifact or key manifest. It SHALL be registered with the off-box verifier before its first use.

#### Scenario: Device key signs an artifact
- **WHEN** an artifact is signed with a device's checkpoint key
- **THEN** verification SHALL fail

#### Scenario: Signature from an external signer
- **WHEN** an external signer returns a signature over the exported bytes
- **THEN** the tool SHALL verify it before it writes the finished envelope

#### Scenario: Development key in a release
- **WHEN** a release build is configured with a key marked as a development key
- **THEN** the build SHALL fail

### Requirement: Documented key ceremony
The repository SHALL contain a runbook for creating, backing up, replacing and withdrawing production keys. It SHALL name the roles of the people involved and the records to keep.

#### Scenario: Rehearsal
- **WHEN** two people who did not write the runbook follow it with development keys
- **THEN** they SHALL obtain a signed release candidate that verifies
- **AND** every place where they had to guess SHALL be corrected

### Requirement: Signed releases
Each published release SHALL include a signed list of its files and container images with their digests. A documented command SHALL let a user check it.

#### Scenario: Changed download
- **WHEN** a user checks a release file that differs from the published one
- **THEN** the check SHALL fail and SHALL name the file

#### Scenario: Release without a signature
- **WHEN** the signed list is missing or does not verify
- **THEN** the release process SHALL stop before publishing
