# Tasks

The old number in brackets is the task in the first version of `pqc-cnsa2-migration-v1`. Groups 1 and 2 can run in any order; group 3 comes last.

## 1. Inventory and ban list

- [x] 1.1 (old 1.1) Write `docs/crypto-inventory.md` with every use of cryptography, its location, algorithm, purpose, running state and protection period, and for each use that depends only on a classical public-key algorithm the planned replacement or the reason it stays; verify by comparing it with a search for all callers of `security::crypto` and all crypto code outside that crate, and add any further function that reports false success to group 2
- [x] 1.2 (old 1.7) Extend the ban list in `deny.toml` as the `crypto-validation-policy` delta names it; verify that `cargo deny check bans` passes and that a trial copy with one banned crate fails

## 2. Refuse instead of pretending

- [x] 2.1 (old 1.2) Make `seed_from_hardware` (`security/src/crypto/csprng.rs`) return an error when a source is missing or fails, check the RNDR status flag, test for RDRAND with CPUID, and use the random source of the operating system in container mode on every architecture; verify with tests for each failure path that the generator stays unseeded, and that the x86-64 container no longer executes RDRAND for its seed
- [x] 2.2 (old 1.3) Make `verify_model_data` (`onnx-rt/src/model_verify.rs`) reject a model whose signature it cannot check; verify with a test that a file ending in `SAIOSMDL` is refused under Enforce and WarnOnly
- [x] 2.3 (new) Report "not verified" in the log and in the container's model information whenever a model was loaded without a successful check, including builds without `verified-boot`; verify with a test for each policy setting and that an unsigned Granite directory still loads
- [x] 2.4 (old 1.4) Make IPC TLS (`ipc/src/tls.rs`) return "unsupported" outside tests and never mark a peer as verified; verify with a refusal test for the start and for unchecked handshake messages
- [x] 2.5 (old 1.4) Make DDS security (`bus/src/dds/security.rs`) return "unsupported" outside tests, for authentication and for the publish and subscribe checks; verify with one refusal test for each
- [x] 2.6 (old 1.4) Make QUIC packet protection and its key schedule (`net/src/quic`) return "unsupported" outside tests, and remove the retired group number `0x6399`; verify with refusal tests, including one from another crate, and a search for the number
- [x] 2.7 (old 1.4) Make the audit `NoopSigner` return "unsupported" outside tests, set `signed_checkpoints` to off by default, and refuse the setting when no signer exists; verify that the default configuration loads, that the refused one names the missing part, that no checkpoint without a signature is written, and that the container's audit log works as before
- [x] 2.8 (new) Refuse signed policy files in `security/src/policy.rs` (`load_from_blob`, `remote_update`) while the signature is not checked; verify with refusal tests there and for `load_external_policy` in the container, and that the active policy stays in place
- [x] 2.9 (found by 1.1) Refuse to sign and to check images in `container/src/deploy.rs`, whose signature was the hash XOR the private key, and switch signing off in the default build configurations; verify with refusal tests for signing, checking and a build that asks for a signature
- [x] 2.10 (found by 1.1) Never mark an audit batch (`security/src/audit/batch_signing.rs`) or a build record (`security/src/supply_chain/attestation.rs`) as signed outside tests, and let the bytes to sign cover every field at any length; verify with refusal tests from another crate and that a refused batch stays pending
- [x] 2.11 (found by 1.1) Check the role for the Root calls of the kernel (`kernel/src/syscall/mod.rs`) even while the role check is off; verify that `auth_create_user`, `sys_shutdown` and `sys_boot_success` are refused without a proven role
- [x] 2.12 (found by 1.1) Let the providers for physical presence (`auth/src/presence`) report "not present" outside tests, because none reads its hardware signal; verify with a refusal test from another crate

## 3. Claims

- [x] 3.1 (old 1.5) Correct the claims in `README.md`, `CLAUDE.md`, `docs/architecture.md`, `docs/nist/*.rst`, `docs/security/nist-800-53-ssp.md`, `docs/requirements.rst`, `docs/boot-security-matrix.md`, `docs/tls-client.md`, `docs/advanced-features-roadmap.md`, `docs/crypto-validation.md`, the headers in `security/src` and the FIPS references in `security/src/compliance` and `security/src/supply_chain`, and replace "is being written" for the migration plan with the names of the three changes; verify with a table for the pull request that lists each claim, its evidence or its correction
- [x] 3.2 (new) Correct the Purpose of `ipc-messaging`, `mgmt-audit-log` and `pqc-crypto` in `openspec/specs`, which a delta cannot change; verify with `scripts/check_openspec_layout.py` and `openspec validate --specs --strict` (15 specs fail it today, for long texts; no other may join them)
- [x] 3.3 (new) Check the whole change; verify that `just test-all`, `just clippy`, `just fmt-check` and the bare-metal builds for x86-64, AArch64 and RISC-V pass

## 4. Findings of the review of 2026-12-31

- [x] 4.1 Report a refused or failed model in the container as not loaded, with the reason, count only usable models for `/readyz`, and remove the inference handler that answers 200 without a session; verify with a test of a directory that holds only a signed model and with a run of the container
- [x] 4.2 Refuse every model in the overlay writer while `require_signed` is set, and correct the comments in `mgmt` that promise a check; verify with refusal tests for junk and for a valid signature
- [x] 4.3 Check the configuration in the first step of `BootSequence` and refuse a policy file there; verify with tests from outside the crate for TLS and for the policy file
- [x] 4.4 Rename `is_verified` of message types to `has_proof_hash`; verify with a test that compares the hashes with the proof files
- [x] 4.5 Correct the last wrong statements (`clean_room.rs`, `attack_surface.rs`, `net/Cargo.toml`, `docs/architecture.puml`) and ban `pqcrypto-mlkem`, `pqcrypto-mldsa`, `pqcrypto-internals` and `oqs-sys`; verify with a search and `cargo deny check bans`
- [x] 4.6 Run the checks of task 3.3 again
  - Result (2026-12-31): `just test-all`, 12 of 13 groups run and pass (7242 tests in `default`); `arch-apple` needs a macOS host. Clippy, the format check, the `formal-gate` and `verified-boot` sets, the bare-metal builds, Tegra234, UEFI and both containers pass. A release container with Granite and a signed model answered a chat request, listed the signed model as refused and stayed ready

## Workflow follow-up

- Archive this change before `pqc-cnsa2-migration-v1`: it creates the spec `crypto-algorithm-policy`, to which the other one adds.
