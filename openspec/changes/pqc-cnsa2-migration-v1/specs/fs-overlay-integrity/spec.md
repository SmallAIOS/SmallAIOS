# Spec Delta

## MODIFIED Requirements

### Requirement: Optional signature sidecar
When `fs.overlay.require_signed = true`, every `model_load` from the upper layer SHALL find and verify a `<name>.sig` sidecar containing a signed artifact envelope for the file. Missing sidecar SHALL return `-EAUTH`. Invalid signature SHALL return `-EAUTH` and append an audit record. When `fs.overlay.require_signed = false`, a missing sidecar SHALL be allowed and reported as "not verified". A sidecar that is present but invalid SHALL cause the load to fail with `-EAUTH`.

#### Scenario: Required-signed missing rejected
- **WHEN** `fs.overlay.require_signed = true` and `/data/models-upper/foo.onnx.sig` is absent
- **AND** ONNX runtime calls `model_load("/models/foo.onnx")`
- **THEN** the load SHALL fail with `-EAUTH`
- **AND** an audit record `model_load_unsigned` SHALL be appended

#### Scenario: Required-signed invalid rejected
- **WHEN** `fs.overlay.require_signed = true` and the sig sidecar fails verification, or its envelope is not for the purpose `model`, names another model, or is not signed by a trusted model key
- **THEN** the load SHALL fail with `-EAUTH`
- **AND** an audit record `model_signature_invalid` SHALL be appended

#### Scenario: Default-off allows unsigned
- **WHEN** `fs.overlay.require_signed = false` and a model has no sig sidecar
- **THEN** the load SHALL succeed (subject to fingerprint verify)
- **AND** the model SHALL be reported as "not verified"

#### Scenario: Signature not required but invalid
- **WHEN** `fs.overlay.require_signed = false` and a sidecar is present but fails verification
- **THEN** the load SHALL fail with `-EAUTH`
- **AND** an audit record `model_signature_invalid` SHALL be appended

#### Scenario: Policy flip rejects existing unsigned
- **WHEN** an unsigned model exists in the upper
- **AND** an operator flips `fs.overlay.require_signed` to `true`
- **THEN** subsequent `model_load` of that model SHALL fail with `-EAUTH`
- **AND** the file remains in place — re-uploading with a sig restores access

### Requirement: Lower-layer integrity unchanged
Files read from the lower (squashfs) layer SHALL continue to use the `fs-integrity` per-block SHA-384 manifest verification. The overlay SHALL NOT add any second-layer hash check on top of the lower; the manifest is sufficient. The merged read path SHALL apply the appropriate verification per-source.

#### Scenario: Lower file uses block-level manifest
- **WHEN** a read targets a lower-only file
- **THEN** verification SHALL be the per-block SHA-384 manifest check from `fs-integrity`
- **AND** the overlay SHALL NOT add a second check

#### Scenario: Upper file uses sidecar fingerprint
- **WHEN** a read targets an upper-layer file
- **THEN** verification SHALL be the file-level SHA-3-256 sidecar check
- **AND** the lower's manifest SHALL NOT be consulted for this file

## RENAMED Requirements

- FROM: `### Requirement: Optional ML-DSA-65 signature sidecar`
- TO: `### Requirement: Optional signature sidecar`
