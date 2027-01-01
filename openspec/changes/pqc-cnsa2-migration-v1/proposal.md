# Proposal

## Why

The project says it runs post-quantum cryptography by default. It does not. On `develop` (b5405c4), "ML-KEM-768" and "ML-DSA-65" give a wrong result for every NIST ACVP vector for key generation, encapsulation and signing, and refuse every valid NIST signature. They interoperate with nothing but themselves. No signature protects a running system either. At the same time, the outside deadline moved closer: on 2026-12-30 NIST and NSA asked for a quick move away from Ed25519, P-256 and similar curves, and those are what our working code relies on.

Two facts make this the right moment. The repair is small: ten local corrections in a trial copy made all vectors with a computed result pass. The checks that refuse malformed keys are still missing and are part of Phase 0B. And nothing signed is deployed yet, so formats and key sizes can still change at no cost.

## What Changes

The work has six ordered phases. Each has a done-criterion in `design.md`.

- **Phase 0A, stop false assurance.** Checks that accept anything (model signature, IPC TLS, DDS security, QUIC encryption, all-zero random seed) refuse instead. Documents stop claiming what the code does not do. The inventory of all cryptographic uses is written first. In container mode the seed comes from the operating system.
- **Phase 0B, repair.** ML-KEM-768 and ML-DSA-65 follow FIPS 203 and FIPS 204. NIST ACVP and Wycheproof vectors run as blocking tests. **BREAKING**: every existing ML-KEM and ML-DSA key, ciphertext and signature becomes invalid.
- **Phase 1, agility and levels.** Algorithm identifiers and two profiles (`default`, `cnsa2`), ML-KEM-1024, ML-DSA-87, and a CI check that keeps the inventory complete.
- **Phase 2, signatures that cannot be repaired later.** One signed envelope for kernel images, updates, models, policy and releases, signed with ML-DSA-87 over SHA-384. Three offline root keys of which two must sign, rotation, revocation and rollback protection. An LMS verifier and two LMS public keys give a way out if ML-DSA itself fails. **BREAKING**: replaces the `SAIOBOOT`, squashfs-footer, delta, overlay and model signature formats.
- **Phase 3, TLS client.** HelloRetryRequest is supported, so that classical-only servers still work. X25519MLKEM768 is offered first by default, ML-DSA certificates are accepted, and a `cnsa2` profile uses ML-KEM-1024 only. **BREAKING**: RSA certificate-verify keys below 3072 bits are refused, as the spec already demands.
- **Phase 4, entropy and side channels.** A standard random generator (HMAC_DRBG), real random sources on bare metal, constant-time Ed25519 and AES, erasure of secrets.
- **Phase 5, evidence.** Bounded proofs, a package for an outside reviewer, and a record of the validation routes.

**Build or adopt.** The recommendation is to keep our own Rust code and use independent implementations only as test oracles. wolfCrypt stays declined. This is an owner decision, together with nine others; see `design.md`, "Owner decisions".

**Not part of this change**

- Hardware roots of trust, UEFI Secure Boot and fuses (`boot-root-of-trust-v1`).
- NVIDIA's own signed firmware, which we cannot re-sign.
- A TLS server (`zenoh-telemetry-transport-v1`) and a real QUIC implementation.
- An XMSS verifier, LMS for everyday signatures, P-384, certificate status checks (CRL, OCSP), SLH-DSA, and a FIPS 140-3 certificate. Each has a named trigger in `design.md`.

## Capabilities

### New Capabilities
- `crypto-algorithm-policy`: algorithm identifiers, the `default` and `cnsa2` profiles, the inventory of cryptographic uses, and the rule that unfinished security code refuses rather than accepts.
- `signed-artifact-envelope`: the one signed format for kernel images, updates, models, policy and releases, and its verification rules.
- `signing-key-lifecycle`: root and role keys, signing outside the device, the emergency change of algorithm, rotation, revocation, rollback protection and release signing.

### Modified Capabilities
- `pqc-crypto`: conformance to the final standards, the larger parameter sets, key checks, model signatures, fail-closed random source with a standard generator, constant time, erasure of secrets. The unused generic hybrid mode is removed.
- `crypto-validation-policy`: vectors for every parameter set including rejection cases, independent oracles, a wider ban list, and wording rules for conformance claims.
- `tls-client-handshake`: hybrid key exchange by default, HelloRetryRequest, ML-DSA signatures, the `cnsa2` profile.
- `tls-client-cert-chain`: ML-DSA certificates.
- `ipc-messaging`: no security claim from an unfinished TLS layer.
- `fs-integrity`, `fs-squashfs-readonly`, `fs-delta-update`, `fs-overlay-integrity`, `fs-overlay-write`, `fs-overlay-syscalls`: the signed envelope and SHA-384 replace fixed ML-DSA-65 fields.
- `mgmt-audit-log`, `mgmt-config-layout`: signed checkpoints and the overlay setting refer to the envelope; no empty signatures.

## Impact

- **Code:** `security` (most of the work), `onnx-rt/src/model_verify.rs`, `kernel/src/{boot_integrity,state}.rs`, `fs` (squashfs, delta, overlay), `tls-client`, `ipc/src/tls.rs`, `bus/src/dds/security.rs`, `net/src/quic`, `mgmt/src/audit`, `container/src/model_manager.rs`, `xtask`, `fuzz`, `deny.toml`, `ci/test-matrix.toml`, `release.yml`.
- **Dependencies:** none in production. New test-only crates in the separate `fuzz` workspace.
- **Repository size:** the raw vector files are about 47 MB for all parameter sets; only the parts we use are checked in, in compact form.
- **Other changes that must be adjusted:** `formal-proving-and-redteam-v1` (its reference crates implement the old drafts), `boot-root-of-trust-v1`, `remote-update-v1`, `remote-attestation-v1`, `op-tee-bridge-v1`, `fpga-manager-v1` (all fix ML-DSA-65), and `zenoh-telemetry-transport-v1` (new mutual TLS built on Ed25519 certificates).
- **Granite on the Orin** is not blocked. Unsigned models still load in development mode, with a log entry that says so.
