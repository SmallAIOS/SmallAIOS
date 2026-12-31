# Design

## Context

Why this is needed is in `proposal.md`. The places below were read on the merged base of this branch on 2026-12-30.

| Place | What it does today |
|---|---|
| `onnx-rt/src/model_verify.rs`, `verify_model_data` | Returns `Verified` for any file that ends in `SAIOSMDL`. `load_model` then drops the result, so nobody sees "unsigned" either. The policy there is fixed to `WarnOnly`. |
| `ipc/src/tls.rs` | Three messages with any content lead to `Established` and `peer_verified = true` |
| `bus/src/dds/security.rs` | Any token that is not empty is `Authenticated`; publish and subscribe are always allowed |
| `net/src/quic/{protection,tls}.rs` | XOR in place of encryption, key derivation and hash. The warning comments are already there. |
| `security/src/policy.rs`, `load_from_blob` | Reads the signature field and ignores it. `remote_update` and the container's `load_external_policy` rely on it. **The original task list did not name this one.** |
| `mgmt/src/audit/checkpoint.rs`, `NoopSigner` | Returns an empty signature. The ring then skips the checkpoint and says nothing. `AuditConfig::v1_defaults` has `signed_checkpoints: true`, although the comments call it off by default. |
| `security/src/crypto/csprng.rs`, `seed_from_hardware` | Zeros after a failure of RDRAND or `getentropy`, without RNDR, and on RISC-V. No CPUID check and no RNDR status flag. |

The search for the inventory (task 1.1) found more of the same kind:

| Place | What it did |
|---|---|
| `container/src/deploy.rs`, `ImageSigningConfig` | The "signature" was the hash XOR the private key, so it gave the key away |
| `security/src/audit/batch_signing.rs`, `security/src/supply_chain/attestation.rs` | Any bytes of the right length count as a signature |
| `kernel/src/syscall/mod.rs`, `dispatch` | The role check is off in every image, also for the calls that only Root may make |
| `auth/src/presence` | Physical presence is the value that the constructor got; no hardware is read |
| `container/src/main.rs`, `/readyz`, `/v1/models`, `/v1/inference` | Reported a refused model as loaded and ready, and answered requests for it with 200 when no model had a session (found by the review) |
| `fs/src/overlay/write.rs`, `require_signed` | Any bytes counted as the required signature (found by the review) |
| `container/src/boot.rs`, `BootSequence` | Reached `Ready` with TLS or a policy file in the configuration (found by the review) |
| `security/src/message_types.rs`, `is_verified` | Any hash that is not zero counted as a completed proof (found by the review) |
| `container/src/config.rs`, `enable_tls`; `container/src/boot.rs`, model whitelist | Settings that were accepted and had no effect. They are refused with tasks 2.4 and 2.8. |

The TLS client in the container (`tls-client/src/std_io/mod.rs`) is the only running program that uses `seed_from_hardware`.

## Goals / Non-Goals

**Goals**

- No code path reports success for a check that it did not make.
- Every claim in the documents is true or gone.

**Non-Goals**

- Making any of these functions work. That comes later, or never.
- A new data format, key format or algorithm level.

## Decisions

### D1. Refuse with an error, do not delete

The functions keep their interfaces and return an "unsupported" error; they do not panic. Deleting the modules was the alternative. It would be cleaner, but later changes build on these interfaces, and the state machines and framing are worth keeping.

Test doubles that succeed stay possible, but only where a product build cannot reach them. `#[cfg(test)]` covers tests inside a crate only. `security/tests/integration_tls_crypto.rs` uses the QUIC code from another crate, so its success checks become refusal checks or move into `net`.

### D2. A trailer is refused under WarnOnly too

A model with signature data that nobody can check may have been changed. An unsigned one makes no claim. So `WarnOnly` accepts the second and refuses the first. `Disabled` skips the check, and the result says so.

### D3. "Not verified" is visible

`load_model` hands the result to its caller. The container writes "not verified" to the log and shows it in its model information. A build without the `verified-boot` feature makes no check at all, so it says "not verified" for every model.

### D4. Signed checkpoints are off by default

Refusing the setting while the default asks for it would refuse the default configuration. The default therefore becomes `false`, and `true` is an error that names the missing signer. A ring without checkpoints keeps working without a signer, as the container uses it today.

### D5. The container takes its seed from the operating system

Hosted builds on every architecture call `getentropy`, as AArch64 already does. A failure is an error. Bare metal keeps RDRAND, now after a CPUID check, and RNDR with its status flag. RISC-V has no source yet and returns an error.

The seed stays at 32 bytes, and the generator stays as it is. Both change in a later phase.

### D6. The policy file is refused, the format stays

`load_from_blob` and `remote_update` return an error until a signature can be checked. Wiring in today's ML-DSA was the alternative. It would check against an algorithm that does not follow its standard, and the field has only 64 bytes, which no ML-DSA signature fits. The parser of the payload stays testable by itself.

### D7. Claims describe the state on the day of the merge

`feature/docs-current-state` already corrected many documents. The claims task starts from that text and does not repeat it. ML-KEM and ML-DSA are described as "fails the NIST vectors" until `pqc-fips-conformance-v1` changes the code, and that change updates the wording.

### D8. Only the Root calls of the kernel are refused

No session can prove a role today, so a full role check would refuse every system call that needs a login. That would stop the paths that work. The three Root calls have no caller that works today; refusing them costs nothing and closes the largest hole. The check of the other roles stays off, and the comments and documents say so. Turning it on needs the session table in the kernel, which is work of its own.

### D9. The overlay refuses every model under `require_signed`

The writer has no key, so it cannot tell a signature from junk. Giving it the key and checking before the rename was the alternative. ML-DSA verification needs more stack than the kernel has, and the writer is meant for a system call; the signature format also changes with task 4.7 of `pqc-cnsa2-migration-v1`. That task adds the check. The setting stays on by default, because nothing uses the writer today and refusing is the safe side.

### D10. "Loaded" means usable

The container's `loaded` in `/v1/models` now says whether an endpoint can use the model, and `/readyz` counts only such models. Before, both meant "the scan found the file". The answer of the old metadata handler ("execution pending") is gone; a model without a session gives 404. This also corrects models that fail for reasons other than a signature.

## Who edits which file

This change and `pqc-fips-conformance-v1` can run in parallel.

| File | Owner |
|---|---|
| `security/src/crypto/{ml_kem,ml_dsa,sha3,hybrid}.rs`, `docs/crypto-validation.md` after its first correction here, `ci/test-matrix.toml` | `pqc-fips-conformance-v1` |
| `security/src/crypto/csprng.rs`, `security/src/{policy.rs,compliance,supply_chain}`, `deny.toml` and all other files named here | this change |

## Decisions of the owner

- Taken: own Rust code, no C (decision 1 in `pqc-cnsa2-migration-v1`). The wider ban list follows from it.
- Taken on 2026-12-31 and without effect on this change: decisions 5 (no conversion of old ML-KEM and ML-DSA data), 6 (`require_pqc` stays off for now) and 11 (failed crypto checks warn for now).
- Open, and not anticipated here: all others. Two are close. Decision 8 (reading the NSA documents): until then no text may claim CNSA 2.0 support. Decision 2 (level of the signatures): the plans of other changes that name ML-DSA-65 are not touched here; see task 4.14 in `pqc-cnsa2-migration-v1`.

## Risks / Trade-offs

- [A demo depends on a false success] → Development builds can still switch a check off; the state is then shown as "not verified".
- [Another false success exists that nobody listed] → The inventory task searches all of the code for it, not only the places in the table.
- [Refusal tests replace success tests and coverage drops] → The framing and state-machine parts keep their tests; the coverage job shows the difference.

## Migration Plan

One commit or pull request per task. Rollback is a revert. No stored data changes. A configuration file that sets `signed_checkpoints = true` has to be changed; the error says so.
