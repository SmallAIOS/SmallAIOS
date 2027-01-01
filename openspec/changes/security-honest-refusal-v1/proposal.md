# Proposal

## Why

Several security functions report success for work they do not do. A model file that ends in the right eight bytes counts as "verified". The IPC and DDS code mark any peer as authenticated. A signed policy file is accepted without a look at its signature. The random generator can start from an all-zero seed without an error. A false "yes" is worse than a missing feature, because people build on it.

This is phase 0A of the plan in `pqc-cnsa2-migration-v1`. It was split off so that it can be finished and archived alone. It needs no owner decision that is still open.

## What Changes

- A security function without a complete implementation returns an error: model signature check, IPC TLS, DDS security, QUIC packet protection, audit checkpoint signer, signed policy file, image, audit batch and build record signatures, physical presence, and the Root calls of the kernel while no session can prove a role.
- **BREAKING**: a model with a signature trailer is refused under both `Enforce` and `WarnOnly`. An unsigned model still loads in development mode, and is reported as "not verified".
- **BREAKING**: signed audit checkpoints are off by default, because no signer exists. Asking for them is an error.
- The random generator stays unusable if no source delivers a complete seed. In container mode the seed comes from the operating system on every processor architecture.
- `docs/crypto-inventory.md` lists every use of cryptography.
- Documents and code comments stop claiming what the code does not do.
- The ban list in `deny.toml` names the newer bindings to C cryptography.

**Not part of this change**

- Correct ML-KEM and ML-DSA: `pqc-fips-conformance-v1`.
- Real signature checks, a new random generator, entropy sources on bare metal, and the CI check for the inventory: `pqc-cnsa2-migration-v1`.

## Capabilities

### New Capabilities
- `crypto-algorithm-policy`: unfinished security code refuses rather than accepts, and the inventory of cryptographic uses exists. Later phases add identifiers and profiles.

### Modified Capabilities
- `crypto-validation-policy`: a wider ban list and wording rules for conformance claims.
- `pqc-crypto`: no random output without a seed, a container seed from the operating system, no "verified" for a model signature that cannot be checked, and no claim of an IPC TLS server.
- `ipc-messaging`: no security claim from an unfinished TLS layer.
- `mgmt-audit-log`: no checkpoint without a signature.

## Impact

- **Code:** `security/src/crypto/csprng.rs`, `security/src/audit/batch_signing.rs`, `kernel/src/syscall`, `auth/src/presence`, `security/src/policy.rs`, `security/src/compliance`, `security/src/supply_chain`, `onnx-rt/src/model_verify.rs`, `ipc/src/tls.rs`, `bus/src/dds/security.rs`, `net/src/quic`, `mgmt/src/{config,validate}.rs`, `mgmt/src/audit`, `container/src`, `deny.toml`.
- **Tests:** about a dozen existing tests check the false success and have to change with the code.
- **Granite** is not affected: unsigned models still load, with a note that says so.
- **Dependencies:** none.
