# Proposal

## Why

No signature protects a running SmallAIOS system, and the project has only the smaller post-quantum parameter sets. At the same time, the outside deadline moved closer: on 2026-12-30 NIST and NSA asked for a quick move away from Ed25519, P-256 and similar curves, and those are what our working code relies on.

This is the right moment, because nothing signed is deployed yet. Formats and key sizes can still change at no cost.

Two first steps were split off on 2026-12-30 so that they can be finished alone. `security-honest-refusal-v1` (phase 0A) makes unfinished security code refuse. `pqc-fips-conformance-v1` (phase 0B) repairs ML-KEM-768 and ML-DSA-65, which today fail the NIST vectors. This change holds the overall plan, the owner decisions and the phases after them.

## What Changes

The whole plan has six ordered phases. Each has a done-criterion in `design.md`. Phases 0A and 0B are in the two changes named above; the rest is here.

- **Phase 1, agility and levels.** Algorithm identifiers and two profiles (`default`, `cnsa2`), ML-KEM-1024, ML-DSA-87, and a CI check that keeps the inventory complete.
- **Phase 2, signatures that cannot be repaired later.** One signed envelope for kernel images, updates, models, policy and releases, signed with ML-DSA-87 over SHA-384. Three offline root keys of which two must sign, rotation, revocation and rollback protection. An LMS verifier and two LMS public keys give a way out if ML-DSA itself fails. **BREAKING**: replaces the `SAIOBOOT`, squashfs-footer, delta, overlay and model signature formats.
- **Phase 3, TLS client.** HelloRetryRequest is supported, so that classical-only servers still work. X25519MLKEM768 is offered first by default, ML-DSA certificates are accepted, and a `cnsa2` profile uses ML-KEM-1024 only. **BREAKING**: RSA certificate-verify keys below 3072 bits are refused, as the spec already demands.
- **Phase 4, entropy and side channels.** A standard random generator (HMAC_DRBG), real random sources on bare metal, constant-time Ed25519 and AES, erasure of secrets.
- **Phase 5, evidence.** Bounded proofs, a package for an outside reviewer, and a record of the validation routes.

**Build or adopt.** Decided by the owner on 2026-12-30: our own Rust code, no C. Rust libraries serve only as test oracles. On 2026-12-31 the owner also decided: failed crypto checks warn and are not made required checks for now, TLS keeps accepting servers without post-quantum key exchange for now, and old ML-KEM and ML-DSA data gets no conversion. Six owner decisions and a part of a seventh are open; see `design.md`, "Owner decisions".

**Not part of this change**

- Hardware roots of trust, UEFI Secure Boot and fuses (`boot-root-of-trust-v1`).
- NVIDIA's own signed firmware, which we cannot re-sign.
- A TLS server (`zenoh-telemetry-transport-v1`) and a real QUIC implementation.
- An XMSS verifier, LMS for everyday signatures, P-384, certificate status checks (CRL, OCSP), SLH-DSA, and a FIPS 140-3 certificate. Each has a named trigger in `design.md`.

## Capabilities

### New Capabilities
- `signed-artifact-envelope`: the one signed format for kernel images, updates, models, policy and releases, and its verification rules.
- `signing-key-lifecycle`: root and role keys, signing outside the device, the emergency change of algorithm, rotation, revocation, rollback protection and release signing.

### Modified Capabilities
- `crypto-algorithm-policy` (created by `security-honest-refusal-v1`): algorithm identifiers, the `default` and `cnsa2` profiles, and a CI check that keeps the inventory complete.
- `pqc-crypto`: the larger parameter sets, model signatures, a standard random generator with real sources, constant time, erasure of secrets. The unused generic hybrid mode is removed.
- `crypto-validation-policy`: a named corpus for the larger parameter sets, LMS and the generator.
- `tls-client-handshake`: hybrid key exchange by default, HelloRetryRequest, ML-DSA signatures, the `cnsa2` profile.
- `tls-client-cert-chain`: ML-DSA certificates.
- `fs-integrity`, `fs-squashfs-readonly`, `fs-delta-update`, `fs-overlay-integrity`, `fs-overlay-write`, `fs-overlay-syscalls`: the signed envelope and SHA-384 replace fixed ML-DSA-65 fields.
- `mgmt-audit-log`, `mgmt-config-layout`: signed checkpoints and the overlay setting refer to the envelope.

## Impact

- **Code:** `security` (most of the work), `onnx-rt/src/model_verify.rs`, `kernel/src/{boot_integrity,state}.rs`, `fs` (squashfs, delta, overlay), `tls-client`, `mgmt/src/audit`, `container/src/model_manager.rs`, `xtask`, `fuzz`, `ci/test-matrix.toml`, `release.yml`.
- **Dependencies:** none in production. New test-only crates in the separate `fuzz` workspace.
- **Repository size:** grows by the compact vectors for the larger parameter sets.
- **Other changes that must be adjusted:** `boot-root-of-trust-v1`, `remote-update-v1`, `remote-attestation-v1`, `op-tee-bridge-v1`, `fpga-manager-v1` (all fix ML-DSA-65), and `zenoh-telemetry-transport-v1` (new mutual TLS built on Ed25519 certificates).
- **Granite on the Orin** is not blocked. Unsigned models still load in development mode, with a log entry that says so.
